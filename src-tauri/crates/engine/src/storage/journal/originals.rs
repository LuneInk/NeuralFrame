//! Bind original copies to the owner manifest, not an arbitrary path supplied
//! by a deployment journal. Old live and archived restores use different rules.
use super::*;

fn backup_path(root: &Path, receipt: &Value, row: &Value) -> Result<PathBuf> {
    let prefix = match receipt.get("backupPrefix") {
        None | Some(Value::Null) => "",
        Some(value) => value.as_str().ok_or(Invalid)?,
    };
    if !prefix.is_empty() && !prefix.strip_prefix("originals/").is_some_and(valid_id) {
        return Err(Invalid);
    }
    let relative = normalize(string(&row["rel"])?)?;
    child(root, &format!("{BACKUP}/{prefix}/{relative}"))
}

pub(super) fn single(
    root: &Path,
    receipt: &Value,
    row: &Value,
    backup_rel: Option<&Value>,
    expected: Option<&Value>,
) -> Result<Value> {
    let file = backup_path(root, receipt, row)?;
    if let Some(rel) = backup_rel
        && key(&file) != key(&target(root, rel)?)
    {
        return Err(Invalid);
    }
    let rel = string(&row["rel"])?;
    if !file.is_file() {
        return Err(interrupted(format!(
            "缺少原始文件备份或备份路径无效：{rel}"
        )));
    }
    let hash = sha256(&file)?;
    if row.get("originalSha256").is_some_and(|h| *h != hash) || expected.is_some_and(|h| *h != hash)
    {
        return Err(interrupted(format!("原始文件备份与中断记录不一致：{rel}")));
    }
    Ok(json!({"rel":rel,"backup":rel_path(root,&file)?,"sha256":hash}))
}

pub(super) fn recheck(root: &Path, entry: &Value) -> Result<()> {
    let path = target(root, &entry["backup"])?;
    let rel = string(&entry["rel"])?;
    if !path.is_file() {
        return Err(interrupted(format!("原始文件备份在恢复期间消失：{rel}")));
    }
    if !hash_matches(&path, &entry["sha256"])? {
        return Err(interrupted(format!(
            "原始文件备份在恢复期间发生变化：{rel}"
        )));
    }
    Ok(())
}

pub(super) fn manifest_entry<'a>(root: &Path, state: &'a Value) -> Result<Option<&'a Value>> {
    let manifest_key = key(&child(root, MANIFEST)?);
    for file in list(&state["files"])? {
        if key(&target(root, &file["rel"])?) == manifest_key {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

pub(super) fn receipt(root: &Path, state: &Value) -> Result<Option<Value>> {
    if let Some(archive) = state.get("archiveRestore") {
        let file = archive_path(root, archive)?;
        if !hash_matches(&file, &archive["sha256"])? {
            return Err(interrupted("归档备份清单缺失或与中断记录不一致。"));
        }
        return read_receipt(root, &file).map(Some);
    }
    let Some(item) = manifest_entry(root, state)?.filter(|entry| entry["existed"] == true) else {
        return Ok(None);
    };
    let file = target(root, &item["snapshot"])?;
    if !hash_matches(&file, &item["sha256"])? {
        return Err(interrupted("部署清单快照缺失。"));
    }
    read_receipt(root, &file).map(Some)
}

fn same_rel(candidate: &str, key: &str) -> bool {
    normalize(candidate).is_ok_and(|rel| rel.to_lowercase() == key)
}

/// Match the JS precedence. The most recent write to installedFileHashes
/// overrides older layers and rollback revisions, including malformed records.
pub(in crate::storage) fn installed<'a>(receipt: &'a Value, rel: &str) -> Option<&'a Value> {
    let key = normalize(rel).ok()?.to_lowercase();
    let mut found = None;
    for records in [
        &receipt["encore"]["files"],
        &receipt["graphicsRoute"]["files"],
        &receipt["optiscaler"]["fixedFiles"],
        &receipt["performanceMonitor"]["files"],
        &receipt["neuralSrFiles"],
        &receipt["mfg"]["files"],
        &receipt["neuralRendering"]["modelFiles"],
    ] {
        for (name, record) in records.as_object().into_iter().flatten() {
            if same_rel(name, &key) {
                found = Some(record.get("installed").unwrap_or(record));
            }
        }
    }
    for (name, value) in receipt["neuralConsumers"].as_object().into_iter().flatten() {
        if same_rel(name, &key) {
            found = Some(value);
        }
    }
    for revision in receipt["componentHistory"].as_array().into_iter().flatten() {
        for file in revision["files"].as_array().into_iter().flatten() {
            if file["rel"]
                .as_str()
                .is_some_and(|name| same_rel(name, &key))
            {
                found = file.get("after");
            }
        }
    }
    for (name, value) in receipt["installedFileHashes"]
        .as_object()
        .into_iter()
        .flatten()
    {
        if same_rel(name, &key) {
            found = Some(value);
        }
    }
    found.filter(|v| valid_hash(v))
}

pub(super) fn replaced<'a>(root: &Path, receipt: &'a Value) -> Result<HashMap<String, &'a Value>> {
    let mut map = HashMap::new();
    for row in list(&receipt["replaced"])? {
        map.insert(key(&target(root, &row["rel"])?), row);
    }
    Ok(map)
}

// Legacy live journals can mean either a restore or a reinstall. Only a
// changed, readable deployment manifest recording these exact installed bytes
// proves a reinstall. Otherwise verify all originals before rolling back.
fn legacy(root: &Path, state: &Value, receipt: &Value) -> Result<Vec<Value>> {
    let rows = replaced(root, receipt)?;
    let live = child(root, MANIFEST)?;
    let old = manifest_entry(root, state)?.ok_or(Invalid)?;
    let changed = if live.is_file()
        && valid_hash(&old["sha256"])
        && sha256(&live).is_ok_and(|hash| hash != old["sha256"])
    {
        read_receipt(root, &live).ok()
    } else {
        None
    };
    let mut verified = Vec::new();
    let mut seen = HashSet::new();
    for item in list(&state["files"])? {
        let Some(expected) = item.get("expected") else {
            continue;
        };
        let file = target(root, &item["rel"])?;
        let Some(row) = rows.get(&key(&file)) else {
            continue;
        };
        if !hash_matches(&file, expected)? {
            continue;
        }
        let rel = string(&row["rel"])?;
        if changed.as_ref().and_then(|v| installed(v, rel)) == Some(expected) {
            continue;
        }
        verified.push(single(root, receipt, row, None, Some(expected))?);
        seen.insert(key(&file));
    }
    if !verified.is_empty() {
        // Preserve the receipt's original ordering when staging later rows.
        for row in list(&receipt["replaced"])? {
            let name = key(&target(root, &row["rel"])?);
            if seen.insert(name.clone()) {
                verified.push(single(root, receipt, rows[&name], None, None)?);
            }
        }
    }
    Ok(verified)
}

pub(super) fn verify(root: &Path, state: &Value, for_restore: bool) -> Result<Vec<Value>> {
    if state["version"] != 2 || present(state, "phase") {
        return Ok(Vec::new());
    }
    let bound = state["archiveRestore"]
        .get("originals")
        .or_else(|| state.get("restoreOriginals"));
    if bound.is_none() && !present(state, "archiveRestore") {
        if for_restore && let Some(previous) = receipt(root, state)? {
            return legacy(root, state, &previous);
        }
        return Ok(Vec::new());
    }

    let receipt = receipt(root, state)?.ok_or(Invalid)?;
    let rows = replaced(root, &receipt)?;
    let mut checked = HashMap::new();
    let mut verified = Vec::new();
    if let Some(entries) = bound {
        for entry in list(entries)? {
            let name = key(&target(root, &entry["rel"])?);
            if checked.contains_key(&name) {
                return Err(Invalid);
            }
            let rel = string(&entry["rel"])?;
            let row = rows.get(&name).ok_or_else(|| {
                interrupted(format!("待恢复记录中的原始备份不属于当前清单：{rel}"))
            })?;
            let mut original = single(
                root,
                &receipt,
                row,
                entry.get("backup"),
                entry.get("sha256"),
            )?;
            if let Some(hash) = entry.get("deployedSha256") {
                original["deployedSha256"] = hash.clone();
            }
            checked.insert(name, original["sha256"].clone());
            verified.push(original);
        }
    }

    for item in list(&state["files"])? {
        let name = key(&target(root, &item["rel"])?);
        let Some(row) = rows.get(&name) else { continue };
        let rel = string(&row["rel"])?;
        if let Some(hash) = checked.get(&name) {
            if item
                .get("expected")
                .is_some_and(|expected| expected != hash)
            {
                return Err(interrupted(format!(
                    "待恢复记录中的目标指纹与原始备份不一致：{rel}"
                )));
            }
        } else if bound.is_some() {
            return Err(interrupted(format!(
                "待恢复记录缺少已写入文件的原始备份校验：{rel}"
            )));
        } else {
            // Pre-binding archive restores only recorded expected for direct
            // copies. Shared configuration merges intentionally omitted it.
            let original = single(root, &receipt, row, None, item.get("expected"))?;
            checked.insert(name, original["sha256"].clone());
            verified.push(original);
        }
    }
    Ok(verified)
}

/// Bind the active receipt and its permanent originals to a registration
/// handoff. A v1 handoff lacked hashes but still required the backups.
pub fn handoff(root: &Path, state: Option<&Value>) -> Result<Value> {
    let file = child(root, MANIFEST)?;
    if !file.is_file() {
        return Err(interrupted("当前部署清单缺失。"));
    }
    let manifest_hash = sha256(&file)?;
    let v2 = state.filter(|s| s["version"] == 2);
    if v2.is_some_and(|s| s["manifestSha256"] != manifest_hash) {
        return Err(interrupted("当前部署清单与中断记录不一致。"));
    }
    let current = read_receipt(root, &file)?;
    let rows = list(&current["replaced"])?;
    if v2.is_some_and(|s| {
        s["originalSha256"]
            .as_array()
            .is_none_or(|a| a.len() != rows.len())
    }) {
        return Err(incomplete());
    }
    let mut hashes = Vec::new();
    for row in rows {
        let original = backup_path(root, &current, row)?;
        if !original.is_file() {
            return Err(interrupted("缺少原始文件备份。"));
        }
        if state.is_some_and(|s| s["version"] == 1) {
            continue;
        }
        let hash = sha256(&original)?;
        if row
            .get("originalSha256")
            .is_some_and(|value| *value != hash)
            || v2.is_some_and(|s| s["originalSha256"][hashes.len()] != hash)
        {
            return Err(interrupted("原始文件备份的指纹与中断记录不一致。"));
        }
        hashes.push(hash);
    }
    Ok(
        json!({"file":file,"current":current,"manifestSha256":manifest_hash,"originalSha256":hashes}),
    )
}

/// Offline process checks may rely only on an executable in a verified
/// receipt. Pending recovery takes precedence over an older checkpoint.
pub fn previous_executable(root: &Path) -> Result<Option<PathBuf>> {
    let pending = child(root, PENDING)?;
    let (file, hash) = if pending.try_exists()? {
        let state = read_json(&pending)?;
        let item = &state["files"][0];
        if state["version"] != 2 || state["files"].as_array().is_none_or(Vec::is_empty) {
            return Ok(None);
        }
        let folder = string(&state["folder"])?;
        if folder_id(folder).is_err()
            || item["snapshot"] != format!("{folder}/0.bin")
            || key(&target(root, &item["rel"])?) != key(&child(root, MANIFEST)?)
        {
            return Ok(None);
        }
        if item["existed"] == true {
            (target(root, &item["snapshot"])?, item["sha256"].clone())
        } else {
            let archive = &state["archiveRestore"];
            if !valid_archive(archive, true) {
                return Ok(None);
            }
            (archive_path(root, archive)?, archive["sha256"].clone())
        }
    } else {
        let Ok(Some(checkpoint)) = read_checkpoint(root) else {
            return Ok(None);
        };
        if checkpoint["kind"] == "archive" || present(&checkpoint, "retiredArchive") {
            let archive = checkpoint
                .get("retiredArchive")
                .unwrap_or(&checkpoint["archiveRestore"]);
            (archive_path(root, archive)?, archive["sha256"].clone())
        } else {
            let hash = checkpoint
                .get("detachManifestSha256")
                .unwrap_or(&checkpoint["manifestSha256"]);
            (child(root, MANIFEST)?, hash.clone())
        }
    };
    if !hash_matches(&file, &hash)? {
        return Ok(None);
    }
    Ok(Some(target(
        root,
        &read_receipt(root, &file)?["game"]["exe"],
    )?))
}
