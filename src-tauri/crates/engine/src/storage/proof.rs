//! Cache markers bind a verified extraction to an archive. For pinned files
//! always compare the bytes to the built-in manifest as well as the marker.
use super::{
    atomic_write, is_redirect,
    journal::{child, key},
    replace::linked,
    sha256,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{collections::HashMap, fs, path::Path};

const MARKER: &str = ".preview-proof.json";
const MAX_RECORD: u64 = 8 * 1024 * 1024;
const INVALID: &str = "Invalid dependency cache";
const MISMATCH: &str = "Dependency does not match the pinned manifest";

fn walk(
    root: &Path,
    dir: &Path,
    required: &mut HashMap<String, &Value>,
    files: &mut Vec<(String, String)>,
) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let info = path.symlink_metadata()?;
        ensure!(!is_redirect(&info), "Linked dependency cache");
        if dir == root && entry.file_name() == MARKER && info.is_file() {
            continue;
        }
        if info.is_dir() {
            walk(root, &path, required, files)?;
        } else {
            ensure!(info.is_file(), INVALID);
            let hash = sha256(&path)?;
            if let Some(pin) = required.remove(&key(&path)) {
                ensure!(pin["sha256"] == hash && pin["size"] == info.len(), MISMATCH);
            }
            files.push((
                path.strip_prefix(root)?
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!(INVALID))?
                    .to_owned(),
                hash,
            ));
        }
    }
    Ok(())
}

fn inventory(root: &Path, expected: &[Value]) -> Result<Vec<(String, String)>> {
    let info = root.symlink_metadata()?;
    ensure!(info.is_dir() && !is_redirect(&info), INVALID);
    let mut required = HashMap::new();
    for pin in expected {
        let file = child(root, pin["path"].as_str().unwrap_or_default())?;
        ensure!(required.insert(key(&file), pin).is_none(), INVALID);
    }
    let mut files = Vec::new();
    walk(root, root, &mut required, &mut files)?;
    ensure!(required.is_empty(), MISMATCH);
    files.sort_unstable();
    Ok(files)
}

fn verify(root: &Path, hash: &str, expected: &[Value]) -> Result<bool> {
    let marker = child(root, MARKER)?;
    let meta = marker.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_RECORD && !is_redirect(&meta),
        INVALID
    );
    let mut proof: Value = serde_json::from_slice(&fs::read(marker)?)?;
    if proof["version"] != 1 || proof["archiveHash"] != hash {
        return Ok(false);
    }
    // Existing records were written with a locale-sensitive ordering. Compare
    // the complete lists in canonical order, retaining duplicate entries.
    let mut files: Vec<(String, String)> = serde_json::from_value(proof["files"].take())?;
    files.sort_unstable();
    Ok(files == inventory(root, expected)?)
}

pub fn valid(root: &Path, archive_hash: &str, expected: &[Value]) -> bool {
    verify(root, archive_hash, expected).unwrap_or(false)
}

pub fn save(root: &Path, archive_hash: &str, expected: &[Value]) -> Result<()> {
    let files = inventory(root, expected)?;
    let marker = child(root, MARKER)?;
    ensure!(!linked(&marker)?, "Linked dependency cache");
    let bytes = serde_json::to_vec(&json!({"version":1,"archiveHash":archive_hash,"files":files}))?;
    ensure!((bytes.len() as u64) <= MAX_RECORD, INVALID);
    atomic_write(&marker, &bytes, true)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prove_loose_files_and_never_accept_rewritten_manifest_hashes() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let dll = dir.join("engine.dll");
        fs::write(&dll, b"pin").unwrap();
        let pins = [json!({"path":"engine.dll","sha256":sha256(&dll).unwrap(),"size":3})];
        save(dir, "archive", &pins).unwrap();
        assert!(valid(dir, "archive", &pins));
        assert!(!valid(dir, "another", &pins));
        fs::create_dir(dir.join("inner")).unwrap();
        fs::write(dir.join("inner").join(MARKER), b"extra").unwrap();
        assert!(!valid(dir, "archive", &pins));
        fs::write(&dll, b"bad").unwrap();
        save(dir, "archive", &[]).unwrap();
        assert!(!valid(dir, "archive", &pins));
        assert!(save(dir, "archive", &pins).is_err());
        fs::hard_link(dir.join(MARKER), dir.join("linked")).unwrap();
        assert!(save(dir, "archive", &[]).is_err());
    }
}
