//! Restore checkpoints survive the transition from rollback to the follow-up
//! restore. They belong to an exact manifest and retain verified originals.
use super::*;

fn valid_checkpoint_id(id: &str) -> bool {
    id.strip_prefix("restore-").is_some_and(valid_id)
}

fn copy_root(root: &Path, id: &str) -> Result<PathBuf> {
    if !valid_checkpoint_id(id) {
        return Err(Invalid);
    }
    child(root, &format!("{RECOVERY}/{id}"))
}
fn preserved(root: &Path, copy_dir: &Path, entry: &Value) -> Result<PathBuf> {
    let path = target(root, &entry["preserved"])?;
    let mut prefix = key(copy_dir);
    prefix.push('\\');
    if !key(&path).starts_with(&prefix) {
        return Err(Invalid);
    }
    Ok(path)
}

fn distinct(root: &Path, values: &Value) -> Result<HashSet<String>> {
    let mut seen = HashSet::new();
    for rel in list(values)? {
        if !seen.insert(key(&child(root, string(rel)?)?)) {
            return Err(Invalid);
        }
    }
    Ok(seen)
}

fn validate_checkpoint(root: &Path, data: &Value) -> Result<()> {
    let entries = list(&data["originals"])?;
    let added = present(data, "restoreAdded");
    let committed = data["phase"] == "committed";
    let archive = data["kind"] == "archive";
    if data["version"] != 1
        || (!archive && data["kind"] != "live")
        || (present(data, "phase") && !committed)
        || (entries.is_empty() && !added)
        || (archive && added)
    {
        return Err(Invalid);
    }
    let mut keys = vec!["version", "id", "kind", "originals"];
    if committed {
        keys.extend(["phase", "removed", "shared"]);
    }
    if added {
        keys.push("restoreAdded");
        valid_added(root, &data["restoreAdded"])?;
    }
    if archive {
        keys.push("archiveRestore");
        if !valid_archive(&data["archiveRestore"], false) {
            return Err(Invalid);
        }
    } else {
        keys.push("manifestSha256");
        if !valid_hash(&data["manifestSha256"]) {
            return Err(Invalid);
        }
        if committed {
            if data["detachPending"] == true {
                keys.extend(["detachPending", "detachManifestSha256"]);
                if !valid_hash(&data["detachManifestSha256"]) {
                    return Err(Invalid);
                }
            } else {
                keys.push("retiredArchive");
                if !valid_archive(&data["retiredArchive"], false) {
                    return Err(Invalid);
                }
            }
        }
    }
    if !matches_keys(data, &keys) {
        return Err(Invalid);
    }
    let copies = copy_root(root, string(&data["id"])?)?;
    let mut seen = HashSet::new();
    for entry in entries {
        let mut fields = vec!["rel", "backup", "sha256", "preserved"];
        if present(entry, "deployedSha256") {
            fields.push("deployedSha256");
            if !valid_hash(&entry["deployedSha256"]) {
                return Err(Invalid);
            }
        }
        if !matches_keys(entry, &fields)
            || !valid_hash(&entry["sha256"])
            || string(&entry["preserved"]).is_err()
            || !seen.insert(key(&child(root, string(&entry["rel"])?)?))
        {
            return Err(Invalid);
        }
        child(root, string(&entry["backup"])?)?;
        preserved(root, &copies, entry)?;
    }
    if committed {
        distinct(root, &data["removed"])?;
        if !distinct(root, &data["shared"])?.is_subset(&seen) {
            return Err(Invalid);
        }
    }
    Ok(())
}

pub fn read_checkpoint(root: &Path) -> Result<Option<Value>> {
    let file = child(root, CHECKPOINT)?;
    if !file.try_exists()? {
        return Ok(None);
    }
    if !file.is_file() {
        return Err(Invalid);
    }
    let checkpoint = read_json(&file).map_err(|_| Invalid)?;
    validate_checkpoint(root, &checkpoint)?;
    Ok(Some(checkpoint))
}

fn check_added(root: &Path, added: &Value, receipt: &Value) -> Result<()> {
    let mut names = HashSet::new();
    for rel in list(&receipt["added"])? {
        names.insert(key(&target(root, rel)?));
    }
    for item in list(added)? {
        if !names.contains(&key(&target(root, &item["rel"])?)) {
            return Err(incomplete());
        }
    }
    Ok(())
}

fn stage_added(
    root: &Path,
    state: &Value,
    existing: Option<&Value>,
    before: &HashMap<String, &Value>,
) -> Result<Option<Value>> {
    let prior = existing.and_then(|previous| previous.get("restoreAdded"));
    let fresh = state.get("restoreAdded");
    if let Some(entries) = prior.or(fresh) {
        let receipt = originals::receipt(root, state)?.ok_or(Invalid)?;
        check_added(root, entries, &receipt)?;
        if let (Some(old), Some(new)) = (prior, fresh)
            // The legacy JSON.stringify check also binds property ordering.
            && serde_json::to_vec(old).map_err(|_| Invalid)?
                != serde_json::to_vec(new).map_err(|_| Invalid)?
        {
            return Err(interrupted("已有未完成的还原检查点与当前中断记录不一致。"));
        }
        return Ok(Some(entries.clone()));
    }
    if existing.is_some() || present(state, "archiveRestore") {
        return Ok(None);
    }
    // Older journals only captured a plugin once removal began. Never infer
    // ownership from a file that appeared after the interruption.
    let receipt = originals::receipt(root, state)?.ok_or(Invalid)?;
    let mut recorded = Vec::new();
    let mut seen = HashSet::new();
    for name in list(&receipt["added"])? {
        let rel = string(name)?;
        if !crate::storage::deployment::binary(rel) || originals::installed(&receipt, rel).is_some()
        {
            continue;
        }
        let path_key = key(&child(root, rel)?);
        if let Some(hash) = before.get(&path_key)
            && seen.insert(path_key)
        {
            recorded.push(json!({"rel":rel,"sha256":hash}));
        }
    }
    Ok((!recorded.is_empty()).then_some(Value::Array(recorded)))
}

fn merge_originals(
    root: &Path,
    id: &str,
    existing: Option<&Value>,
    verified: &[Value],
    before: &HashMap<String, &Value>,
) -> Result<Vec<Value>> {
    let mut merged = Vec::new();
    let mut positions = HashMap::new();
    if let Some(previous) = existing {
        for entry in list(&previous["originals"])? {
            positions.insert(key(&target(root, &entry["rel"])?), merged.len());
            merged.push(entry.clone());
        }
    }
    for entry in verified {
        let rel = string(&entry["rel"])?;
        let path_key = key(&child(root, rel)?);
        let deployed = before
            .get(&path_key)
            .copied()
            .or_else(|| entry.get("deployedSha256"))
            .filter(|hash| **hash != entry["sha256"]);
        let slot = if let Some(&index) = positions.get(&path_key) {
            let previous = &mut merged[index];
            if previous["sha256"] != entry["sha256"]
                || key(&target(root, &previous["backup"])?) != key(&target(root, &entry["backup"])?)
            {
                return Err(interrupted(format!(
                    "原始备份指纹与已有还原检查点不一致：{rel}"
                )));
            }
            previous
        } else {
            let hash = string(&entry["sha256"])?;
            let path = normalize(&format!("{RECOVERY}/{id}/{hash}/{rel}"))?;
            positions.insert(path_key, merged.len());
            merged
                .push(json!({"rel":rel, "backup":entry["backup"],"sha256":hash,"preserved":path}));
            merged.last_mut().ok_or(Invalid)?
        };
        if let Some(hash) = deployed
            && !present(slot, "deployedSha256")
        {
            slot["deployedSha256"] = hash.clone();
        }
    }
    Ok(merged)
}

// Empty directories only, from owned children to their own recovery root.
fn prune(root: &Path, files: &[PathBuf], copies: &Path) -> Result<()> {
    let top = child(root, RECOVERY)?;
    let mut prefix = key(copies);
    prefix.push('\\');
    for file in files {
        for dir in file
            .ancestors()
            .skip(1)
            .take_while(|d| key(d).starts_with(&prefix))
        {
            if fs::remove_dir(dir).is_err() {
                break;
            }
        }
    }
    let _ = fs::remove_dir(copies);
    let _ = fs::remove_dir(top);
    Ok(())
}

pub(super) fn stage(
    root: &Path,
    state: &Value,
    verified: &[Value],
    new_id: &str,
    publish: bool,
) -> Result<Value> {
    let existing = read_checkpoint(root)?;
    let id = match &existing {
        Some(data) => string(&data["id"])?,
        None => new_id,
    };
    let copies = copy_root(root, id)?;
    let mut checkpoint = json!({"version":1, "id":id});
    if let Some(archive) = state.get("archiveRestore") {
        checkpoint["kind"] = json!("archive");
        checkpoint["archiveRestore"] = json!({"name":archive["name"],"sha256":archive["sha256"]});
    } else {
        let manifest = originals::manifest_entry(root, state)?
            .filter(|m| m["existed"] == true && valid_hash(&m["sha256"]))
            .ok_or(Invalid)?;
        checkpoint["kind"] = json!("live");
        checkpoint["manifestSha256"] = manifest["sha256"].clone();
    }
    if let Some(previous) = &existing
        && ["kind", "manifestSha256", "archiveRestore"]
            .iter()
            .any(|name| previous[*name] != checkpoint[*name])
    {
        return Err(interrupted("已有未完成的还原检查点与当前中断记录不一致。"));
    }
    let mut before = HashMap::new();
    for file in list(&state["files"])? {
        if file["existed"] == true && valid_hash(&file["sha256"]) {
            before.insert(key(&target(root, &file["rel"])?), &file["sha256"]);
        }
    }
    let added = stage_added(root, state, existing.as_ref(), &before)?;
    checkpoint["originals"] = Value::Array(merge_originals(
        root,
        id,
        existing.as_ref(),
        verified,
        &before,
    )?);
    if let Some(rows) = added {
        checkpoint["restoreAdded"] = rows;
    }
    validate_checkpoint(root, &checkpoint)?;
    let mut created = Vec::new();
    let result = (|| {
        for entry in list(&checkpoint["originals"])? {
            let dest = preserved(root, &copies, entry)?;
            let rel = string(&entry["rel"])?;
            if dest.try_exists()? {
                if !hash_matches(&dest, &entry["sha256"])? {
                    return Err(interrupted(format!("已留存的原始备份副本损坏：{rel}")));
                }
                continue;
            }
            let source = target(root, &entry["backup"])?;
            if !hash_matches(&source, &entry["sha256"])? {
                return Err(interrupted(format!("原始文件备份在留存前已变化：{rel}")));
            }
            if !publish {
                continue;
            }
            ensure_parent(&dest)?;
            replace::copy_exclusive(&source, &dest)?;
            created.push(dest.clone());
            if !hash_matches(&dest, &entry["sha256"])? {
                return Err(interrupted(format!("原始文件安全副本校验失败：{rel}")));
            }
        }
        if publish {
            publish_json(&child(root, CHECKPOINT)?, &checkpoint)
        } else {
            Ok(())
        }
    })();
    if let Err(e) = result {
        for path in &created {
            let _ = delete_file(path);
        }
        if publish && existing.is_none() {
            let _ = prune(root, &created, &copies);
        }
        return Err(e);
    }
    Ok(checkpoint)
}

fn dedupe(root: &Path, items: &Value, allowed: Option<&HashSet<String>>) -> Result<Vec<Value>> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for rel in optional_list(items)? {
        let name = key(&target(root, rel)?);
        if allowed.is_none_or(|set| set.contains(&name)) && seen.insert(name) {
            result.push(rel.clone());
        }
    }
    Ok(result)
}

pub fn commit_checkpoint(root: &Path, checkpoint: &Value, details: &Value) -> Result<Value> {
    let result = committed(root, checkpoint, details)?;
    publish_json(&child(root, CHECKPOINT)?, &result)?;
    Ok(result)
}

pub(in crate::storage) fn committed(
    root: &Path,
    checkpoint: &Value,
    details: &Value,
) -> Result<Value> {
    validate_checkpoint(root, checkpoint)?;
    let mut originals = HashSet::new();
    for entry in list(&checkpoint["originals"])? {
        originals.insert(key(&target(root, &entry["rel"])?));
    }
    let mut result = json!({
        "version":1, "id":checkpoint["id"], "kind":checkpoint["kind"], "phase":"committed",
    });
    if checkpoint["kind"] == "archive" {
        result["archiveRestore"] = checkpoint["archiveRestore"].clone();
    } else {
        result["manifestSha256"] = checkpoint["manifestSha256"].clone();
        if details["detachPending"] == true {
            result["detachPending"] = json!(true);
            result["detachManifestSha256"] = details["detachManifestSha256"].clone();
        } else {
            let archive = &details["retiredArchive"];
            result["retiredArchive"] = json!({"name":archive["name"],"sha256":archive["sha256"]});
        }
    }
    result["originals"] = checkpoint["originals"].clone();
    result["removed"] = Value::Array(dedupe(root, &details["removed"], None)?);
    result["shared"] = Value::Array(dedupe(root, &details["shared"], Some(&originals))?);
    if let Some(added) = checkpoint.get("restoreAdded") {
        result["restoreAdded"] = added.clone();
    }
    validate_checkpoint(root, &result)?;
    Ok(result)
}

fn checkpoint_receipt(root: &Path, data: &Value) -> Result<Value> {
    let manifest = child(root, MANIFEST)?;
    let committed = data["phase"] == "committed";
    let (file, hash, message) = if data["kind"] == "archive" {
        if manifest.try_exists()? {
            return Err(interrupted(
                "检测到与归档还原检查点冲突的活动部署清单，已保留两边现场。",
            ));
        }
        let reference = &data["archiveRestore"];
        let message = if committed {
            "归档备份清单缺失或与已完成还原检查点不一致。"
        } else {
            "归档备份清单缺失或与还原检查点不一致。"
        };
        (
            archive_path(root, reference)?,
            &reference["sha256"],
            message,
        )
    } else if !committed {
        (
            manifest,
            &data["manifestSha256"],
            "部署清单缺失或与还原检查点不一致。",
        )
    } else if data["detachPending"] == true {
        (
            manifest,
            &data["detachManifestSha256"],
            "外部清理阶段的活动清单缺失或与还原检查点不一致。",
        )
    } else {
        if manifest.try_exists()? {
            return Err(interrupted(
                "已完成还原检查点与当前活动部署清单冲突，已保留现场。",
            ));
        }
        let reference = &data["retiredArchive"];
        (
            archive_path(root, reference)?,
            &reference["sha256"],
            "退役清单缺失或与已完成还原检查点不一致。",
        )
    };
    if !hash_matches(&file, hash)? {
        return Err(interrupted(message));
    }
    let receipt = read_receipt(root, &file)?;
    if data["detachPending"] == true
        && !matches!(
            receipt["restorePhase"].as_str(),
            Some("detach-vulkan" | "detach-external")
        )
    {
        return Err(interrupted("活动清单未处于预期的外部清理阶段。"));
    }
    Ok(receipt)
}

pub fn verify_checkpoint(root: &Path) -> Result<Option<Value>> {
    let Some(data) = read_checkpoint(root)? else {
        return Ok(None);
    };
    let receipt = checkpoint_receipt(root, &data)?;
    if data["phase"] == "committed" {
        let shared = distinct(root, &data["shared"])?;
        for entry in list(&data["originals"])? {
            let file = target(root, &entry["rel"])?;
            if !shared.contains(&key(&file)) && !hash_matches(&file, &entry["sha256"])? {
                return Err(interrupted(format!(
                    "已提交还原的目标文件缺失或与原件指纹不一致：{}",
                    string(&entry["rel"])?
                )));
            }
        }
        for rel in list(&data["removed"])? {
            if target(root, rel)?.try_exists()? {
                return Err(interrupted(format!(
                    "已提交还原应移除的文件仍然存在：{}",
                    string(rel)?
                )));
            }
        }
    } else {
        if let Some(added) = data.get("restoreAdded") {
            check_added(root, added, &receipt)?;
        }
        let rows = originals::replaced(root, &receipt)?;
        for entry in list(&data["originals"])? {
            let name = key(&target(root, &entry["rel"])?);
            let rel = string(&entry["rel"])?;
            let row = rows.get(&name).ok_or_else(|| {
                interrupted(format!("还原检查点中的原始备份不属于当前清单：{rel}"))
            })?;
            originals::single(
                root,
                &receipt,
                row,
                entry.get("backup"),
                entry.get("sha256"),
            )?;
        }
    }
    Ok(Some(data))
}

/// Used only after the checkpoint has been retired. Never delete a sibling
/// user's recovery copies, even if two interruptions happened on the same day.
pub fn remove_copies(root: &Path, checkpoint: &Value) -> Result<()> {
    validate_checkpoint(root, checkpoint)?;
    let copies = copy_root(root, string(&checkpoint["id"])?)?;
    let mut owned = Vec::new();
    for item in list(&checkpoint["originals"])? {
        owned.push(preserved(root, &copies, item)?);
    }
    for file in &owned {
        let _ = delete_file(file);
    }
    prune(root, &owned, &copies)
}
