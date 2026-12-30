//! The preflight only probes locations derived from simulated writes. Reading
//! the catalog or keeping an existing package never creates a probe.
use super::{WriteProbe, existing_parent, replacement};
use crate::{
    components::path_key,
    review::{Failure, rejected},
    storage::{checked_child, deployment::binary},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub fn target_hints(dir: &Path) -> Vec<Value> {
    if dir.components().any(|c| {
        matches!(
            c.as_os_str()
                .to_string_lossy()
                .to_ascii_lowercase()
                .as_str(),
            "windowsapps" | "program files" | "program files (x86)"
        )
    }) {
        vec![
            json!({"id":"protectedDirectory","feature":"游戏目录","level":"info","reason":"目录可能受系统保护，确认后将检查实际写入权限。"}),
        ]
    } else {
        vec![]
    }
}
pub struct WriteTarget {
    root: PathBuf,
    parent: PathBuf,
    local: bool,
}
pub fn collect_targets(dir: &Path, changes: &[Value], profile: &Path) -> Vec<WriteTarget> {
    let mut seen = HashSet::new();
    changes
        .iter()
        .filter(|v| v["directory"] != true)
        .filter_map(|change| {
            let parent = Path::new(change["path"].as_str()?).parent()?;
            let local = parent.starts_with(dir);
            if !local && !parent.starts_with(profile) || !seen.insert(path_key(parent)) {
                return None;
            }
            Some(WriteTarget {
                root: if local { dir } else { profile }.into(),
                parent: parent.to_owned(),
                local,
            })
        })
        .collect()
}
fn failed(rel: &str, cleanup: bool) -> anyhow::Error {
    let msg = if cleanup {
        "无法清理写入检查文件，已停止应用。请检查删除权限或文件占用。"
    } else {
        "无法写入目标位置，请检查目录权限或文件占用。"
    };
    Failure(
        json!({"ok":false,"code":"errNoWriteAccess","message":msg,"outcome":"notStarted",
        "issues":[{"kind":"notWritable","phase":"preflight","rel":rel}]}),
    )
    .into()
}
fn denied(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    ) || matches!(error.raw_os_error(), Some(32 | 33))
}
fn issue(rel: &str, error: io::Error) -> anyhow::Error {
    if error.kind() == io::ErrorKind::InvalidInput {
        rejected("errUnsafeTarget", "无效的目标目录")
    } else {
        failed(rel, false)
    }
}
fn relative<'a>(dir: &'a Path, root: &Path) -> &'a str {
    dir.strip_prefix(root)
        .ok()
        .and_then(|p| p.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(".")
}
pub fn check_writes(
    root: &Path,
    targets: &[WriteTarget],
    changes: &[Value],
) -> Result<HashSet<String>> {
    let mut checked = HashSet::new();
    for target in targets {
        let rel = if target.local {
            relative(&target.parent, root)
        } else {
            "共享组件"
        };
        let child = target.parent.strip_prefix(&target.root)?.join(".probe");
        let dir = existing_parent(&target.root, &child.to_string_lossy())
            .map_err(|err| issue(rel, err))?;
        if !checked.insert(path_key(&dir)) {
            continue;
        }
        let rel = if target.local {
            relative(&dir, root)
        } else {
            rel
        };
        let name = format!(".dlss5_write_test_{}", Uuid::new_v4());
        let file = dir.join(&name);
        let mut probe = WriteProbe::create(file.clone()).map_err(|err| issue(rel, err))?;
        let written = probe.write();
        if let Err(error) = probe.remove()
            && (!denied(&error) || probe.remove().is_err())
        {
            return Err(failed(
                if target.local {
                    relative(&file, root)
                } else {
                    &name
                },
                true,
            ));
        }
        written.map_err(|err| issue(rel, err))?;
    }
    for row in changes
        .iter()
        .filter(|row| row["scope"] == "game" && row["action"] == "replace")
    {
        let Some(rel) = row["rel"].as_str().filter(|s| binary(s)) else {
            continue;
        };
        let file = checked_child(root, rel).map_err(|err| issue(rel, err))?;
        if let Err(e) = replacement(&file) {
            if denied(&e) || e.kind() == io::ErrorKind::InvalidInput {
                return Err(issue(rel, e));
            }
            return Err(e.into());
        }
    }
    Ok(checked)
}

pub fn can_write(tx: &crate::storage::transaction::Transaction, dir: &Path) -> bool {
    if tx.preview() || tx.checked_writes.contains(&path_key(dir)) {
        return true;
    }
    if !dir.starts_with(tx.root()) {
        return false;
    }
    let path = dir.join(format!(".dlss5_write_test_{}", Uuid::new_v4()));
    let Ok(mut probe) = WriteProbe::create(path) else {
        return false;
    };
    let result = probe.write();
    let removed = probe
        .remove()
        .or_else(|e| if denied(&e) { probe.remove() } else { Err(e) });
    result.is_ok() && removed.is_ok()
}
