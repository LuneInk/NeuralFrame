use super::*;
use std::time::UNIX_EPOCH;

fn timestamp(file: &Path) -> f64 {
    file.symlink_metadata()
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|stamp| stamp.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |age| age.as_secs_f64() * 1000.0)
}

pub(super) fn files(
    tx: &Transaction,
    manifest: &Value,
    expected: &[Value],
) -> Result<Option<Value>> {
    let matches = |rel: &str, replaced: bool| -> Result<bool> {
        let Some(hash) = journal::installed(manifest, rel) else {
            return Ok(false);
        };
        let target = tx.safe(rel)?;
        if !tx.is_file(&target) || *hash != tx.digest(&target)? {
            return Ok(false);
        }
        Ok(!replaced || *hash != tx.digest(&original_path(tx.root(), manifest, rel)?)?)
    };
    let mut originals = HashMap::new();
    let mut replaced = Vec::new();
    let mut included = HashSet::new();
    for item in rows(&manifest["replaced"]) {
        let rel = text(&item["rel"]);
        let name = key(&tx.safe(rel)?);
        originals.insert(name.clone(), item);
        if matches(rel, true).unwrap_or(false) {
            included.insert(name);
            replaced.push(item.clone());
        }
    }
    let mut added = Vec::new();
    for item in rows(&manifest["added"]) {
        let rel = text(item);
        if !originals.contains_key(&key(&tx.safe(rel)?)) && matches(rel, false).unwrap_or(false) {
            added.push(item.clone());
        }
    }
    if added.is_empty() && replaced.is_empty() && expected.is_empty() {
        return Ok(None);
    }
    // A verified checkpoint may restore a missing direct-copy target. An
    // existing external edit still wins over the old installation's claim.
    for entry in expected {
        let rel = text(&entry["rel"]);
        let target = tx.safe(rel)?;
        let name = key(&target);
        let original = originals
            .get(&name)
            .ok_or_else(|| interrupted(format!("归档备份清单缺少检查点记录的原件项：{rel}")))?;
        if !included.insert(name) {
            continue;
        }
        if !tx.exists(&target) {
            replaced.push((*original).clone());
        } else if !tx.is_file(&target) || entry["sha256"] != tx.digest(&target)? {
            return Err(interrupted(format!(
                "目标文件在恢复期间已被外部修改，已保留当前文件：{rel}"
            )));
        }
    }
    let mut residual = manifest.clone();
    residual["replaced"] = Value::Array(replaced);
    residual["added"] = Value::Array(added);
    residual["addedDirs"] = json!([]);
    if !residual["reshade"].is_object() {
        residual["reshade"] = json!({});
    }
    residual["reshade"]["filesAdded"] = json!([]);
    Ok(Some(residual))
}

fn inspect(tx: &Transaction, path: &Path, expected: &[Value]) -> Result<Option<Value>> {
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or_else(invalid)?;
    if !journal::valid_archive_name(name) {
        return Err(invalid());
    }
    let raw = tx.read_json(path)?;
    if raw["version"] != 1 || !raw["added"].is_array() || !raw["replaced"].is_array() {
        return Ok(None);
    }
    tx.safe(text(&raw["game"]["exe"]))?;
    let mut receipt = crate::storage::wuwa::restore_manifest(tx, &raw, true, false)?;
    migrate_off(&mut receipt);
    optiscaler::preserve_tuned_config(tx, &mut receipt, true)?;
    let Some(residual) = files(tx, &receipt, expected)? else {
        return Ok(None);
    };
    Ok(Some(
        json!({"name":name,"path":path,"at":timestamp(path),"manifest":residual,"rawManifest":raw}),
    ))
}

pub fn recoverable_manifest(root: &Path) -> Result<Option<Value>> {
    let tx = Transaction::begin_restore(root, true)?;
    recoverable(&tx)
}

pub(super) fn recoverable(tx: &Transaction) -> Result<Option<Value>> {
    let root = tx.root();
    let dir = child(root, BACKUP)?;
    if !dir.is_dir() {
        return Ok(None);
    }
    let mut archives = Vec::new();
    for item in fs::read_dir(dir)?.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if !journal::valid_archive_name(&name) {
            continue;
        }
        let Ok(path) = tx.safe(&format!("{BACKUP}/{name}")) else {
            continue;
        };
        if path.is_file() {
            archives.push((timestamp(&path), path));
        }
    }
    archives.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (_, path) in archives {
        if let Ok(Some(found)) = inspect(tx, &path, &[]) {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

pub fn verified_archive(tx: &Transaction, reference: &Value, expected: &[Value]) -> Result<Value> {
    if !journal::valid_archive(reference, true) {
        return Err(interrupted("归档备份清单记录无效。"));
    }
    let path = tx.safe(&format!("{BACKUP}/{}", text(&reference["name"])))?;
    if !tx.is_file(&path) || reference["sha256"] != tx.digest(&path)? {
        return Err(interrupted("归档备份清单缺失或与中断记录不一致。"));
    }
    inspect(tx, &path, expected)?
        .ok_or_else(|| interrupted("归档备份清单与当前游戏文件不匹配，请重新检查。"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retired_receipt_matches_each_residual_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let backup = root.join(BACKUP);
        fs::create_dir(&backup).unwrap();
        let file = root.join("edited.asi");
        fs::write(&file, b"deployed").unwrap();
        let hash = super::super::super::sha256(&file).unwrap();
        let archive = backup.join("manifest.json.done-12");
        let receipt = json!({"version":1,"game":{"exe":"Game.exe"},"replaced":[],"added":["edited.asi","new.asi"],
            "addedDirs":["Empty"],"installedFileHashes":{"edited.asi":hash,"new.asi":hash}});
        fs::write(&archive, receipt.to_string()).unwrap();
        fs::write(root.join("new.asi"), b"different").unwrap();
        let found = recoverable_manifest(root).unwrap().unwrap();
        assert_eq!(found["manifest"]["added"], json!(["edited.asi"]));
        assert_eq!(found["manifest"]["addedDirs"], json!([]));
        fs::write(&file, b"other").unwrap();
        assert!(recoverable_manifest(root).unwrap().is_none());
    }
}
