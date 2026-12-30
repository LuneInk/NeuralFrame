//! Re-verify reviewed binary writes before the external handoff, then again
//! after it. Mismatches after commit must never trigger a second rollback.
use super::{
    is_redirect,
    journal::{self, JournalError},
    replace, sha256,
};
use crate::library::version::Version;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    thread,
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_BASIC_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FileBasicInfo, GetFileInformationByHandleEx,
};

pub fn binary(rel: &str) -> bool {
    rel.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "dll" | "addon" | "addon32" | "addon64" | "asi" | "exe"
        )
    })
}

/// Keep the insertion order, and retain the most recently reviewed spelling
/// for duplicate Windows paths exactly as the frontend's Map does.
pub fn targets(root: &Path, rows: &[Value]) -> Result<Vec<Value>, JournalError> {
    let mut positions: HashMap<String, usize> = HashMap::new();
    let mut result: Vec<Value> = Vec::new();
    for row in rows {
        let Some(rel) = row["rel"].as_str() else {
            continue;
        };
        if row["scope"] != "game"
            || row["purpose"] == "reuse"
            || !binary(rel)
            || !matches!(row["action"].as_str(), Some("add" | "replace"))
            || rel
                .split_once(['/', '\\'])
                .is_some_and(|(part, _)| part.eq_ignore_ascii_case("_DLSS5_Backup"))
        {
            continue;
        }
        let path = journal::child(root, rel)?;
        let key = path.to_string_lossy().to_lowercase();
        let expected = &row["after"]["sha256"];
        if !journal::valid_hash(expected) {
            return Err(JournalError::Invalid);
        }
        if let Some(index) = positions.get(&key) {
            if result[*index]["expected"] != *expected {
                return Err(JournalError::Invalid);
            }
            result[*index]["rel"] = json!(rel);
        } else {
            positions.insert(key.clone(), result.len());
            result.push(json!({"rel":rel,"expected":expected,"key":key}));
        }
    }
    Ok(result)
}

// Bind the digest to the original path's volume, file index, size, last-write
// time and NTFS change time. Reopening after the hash catches a rename over
// an open file even when the replacement copies its size and mtime.
#[derive(PartialEq, Eq)]
pub(crate) struct Stamp {
    volume: u32,
    index: (u32, u32),
    size: u64,
    modified: i64,
    changed: i64,
}

pub(crate) fn stamp(file: &Path) -> io::Result<Stamp> {
    let handle = File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(file)?;
    let meta = handle.metadata()?;
    if !meta.is_file() || is_redirect(&meta) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsafe file target",
        ));
    }
    let ids = replace::file_info(&handle)?;
    let mut info = FILE_BASIC_INFO::default();
    // SAFETY: the handle is valid and the buffer has the specified type and length.
    if unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileBasicInfo,
            (&mut info as *mut FILE_BASIC_INFO).cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Stamp {
        volume: ids.dwVolumeSerialNumber,
        index: (ids.nFileIndexHigh, ids.nFileIndexLow),
        size: meta.len(),
        modified: info.LastWriteTime,
        changed: info.ChangeTime,
    })
}

pub(crate) fn inspect(root: &Path, rel: &str) -> io::Result<Value> {
    let path = journal::child(root, rel).map_err(|e| match e {
        JournalError::Io(e) => e,
        other => io::Error::new(io::ErrorKind::InvalidInput, other),
    })?;
    let before = stamp(&path)?;
    let hash = sha256(&path)?;
    let version = binary(rel)
        .then(|| Version::open(&path).number().filter(|v| v != "0.0.0.0"))
        .flatten();
    match stamp(&path) {
        Ok(after) if before == after => {
            Ok(json!({"size":before.size, "sha256":hash, "version":version}))
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file changed during review",
        )),
    }
}

pub fn verify_target(
    root: &Path,
    rel: &str,
    expected: &str,
    after_commit: bool,
    intent: Option<&str>,
) -> Value {
    let phase = if after_commit {
        "afterCommit"
    } else {
        "beforeCommit"
    };
    let issue = |kind: &str| json!({"issue":{"rel":rel,"kind":kind,"phase":phase}});
    if intent.is_some_and(|hash| !hash.is_empty() && hash != expected) {
        return issue("changed");
    }
    for attempt in 0..=1 {
        match inspect(root, rel) {
            Ok(actual) if actual["sha256"] == expected => return json!({"actual":actual}),
            Ok(_) => return issue("changed"),
            Err(error)
                if attempt == 0
                    && (error.kind() == io::ErrorKind::PermissionDenied
                        || matches!(error.raw_os_error(), Some(32 | 33))) =>
            {
                thread::sleep(Duration::from_millis(50))
            }
            Err(error) => {
                return issue(match error.kind() {
                    io::ErrorKind::NotFound => "missing",
                    io::ErrorKind::InvalidData => "changed",
                    _ => "unreadable",
                });
            }
        }
    }
    issue("unreadable")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::windows::fs::OpenOptionsExt};

    #[test]
    fn only_deployed_binaries_with_consistent_hashes_are_reviewed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let row = |rel: &str, hash: char| {
            json!({"scope":"game","action":"replace",
            "rel":rel,"after":{"sha256":hash.to_string().repeat(64)}})
        };
        let rows = [
            row("Bin/插件.addon64", 'a'),
            row("unknown.ini", 'b'),
            row("_DLSS5_Backup/old.dll", 'b'),
            row(r"bin\插件.addon64", 'a'),
        ];
        let targets = targets(root, &rows).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0]["rel"], r"bin\插件.addon64");
        assert!(super::targets(root, &[row("a.dll", 'a'), row("A.DLL", 'b')]).is_err());
        assert!(super::targets(root, &[row("../outside.dll", 'a')]).is_err());
        assert!(super::targets(root, &[row("a.dll", 'z')]).is_err());
    }

    #[test]
    fn lock_and_drift_report_the_correct_commit_phase() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rel = "addon.asi";
        let file = root.join(rel);
        fs::write(&file, b"installed").unwrap();
        let hash = sha256(&file).unwrap();
        let run = |after| verify_target(root, rel, &hash, after, None);
        assert_eq!(run(false)["actual"]["sha256"], hash);
        assert_eq!(
            verify_target(root, rel, &hash, false, Some("different"))["issue"]["kind"],
            "changed"
        );
        let handle = File::options()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        assert_eq!(run(false)["issue"]["kind"], "unreadable");
        drop(handle);
        fs::write(&file, b"altered").unwrap();
        assert_eq!(run(false)["issue"]["kind"], "changed");
        fs::remove_file(&file).unwrap();
        assert_eq!(
            run(true)["issue"],
            json!({"rel":rel,"phase":"afterCommit","kind":"missing"})
        );
    }
}
