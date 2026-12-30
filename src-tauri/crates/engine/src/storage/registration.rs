//! Private legacy registry namespaces are derived from the verified game
//! directory. No key chosen by a receipt may be passed to a registry writer.
pub mod delta;
pub mod legacy;
pub mod miles;
pub mod vulkan;
use super::{
    atomic_write,
    journal::{self, JournalError, child, key},
    sha256,
    transaction::Transaction,
};
use crate::components::{hash, path_key};
use crate::library::moves;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
pub(super) fn into_journal(error: anyhow::Error) -> JournalError {
    match error.downcast::<JournalError>() {
        Ok(err) => err,
        Err(err) => JournalError::Interrupted(err.to_string()),
    }
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    journal::ensure_parent(path)?;
    atomic_write(path, &serde_json::to_vec_pretty(value)?, true)?;
    Ok(())
}

fn remove_owned(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => Ok(r?),
    }
}

fn remove_empty(path: &Path) -> Result<()> {
    match fs::remove_dir(path) {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(())
        }
        r => Ok(r?),
    }
}

pub fn checked_registry(profile: &Path, root: &Path, manifest: &Value) -> Result<Option<String>> {
    let record = &manifest["legacyRegistry"];
    if record.is_null() {
        return Ok(None);
    }
    let mut expected = namespace(root);
    if record["key"] != expected
        && let Some(previous) = moves::registry_owner(&moves::read_moves(profile)?, root, manifest)
        && !previous.try_exists()?
    {
        expected = namespace(&previous);
    }
    ensure!(
        record["version"] == 1 && record["owned"] == true && record["key"] == expected,
        JournalError::Rejected("errUnsafeTarget", "兼容注册表归属与游戏目录不匹配".into())
    );
    Ok(Some(expected))
}

pub fn detach_registry(tx: &mut Transaction, profile: &Path, manifest: &Value) -> Result<()> {
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_32KEY, KEY_WRITE},
    };
    let Some(name) = checked_registry(profile, tx.root(), manifest)? else {
        return Ok(());
    };
    if tx.preview() {
        tx.external_steps
            .push(json!({"file":"reg.exe","args":["delete",name,"/f","/reg:32"]}));
        return Ok(());
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let dir = r"Software\NeuralFrame\Legacy";
    let leaf = name.rsplit('\\').next().ok_or(JournalError::Unsafe)?;
    match hkcu
        .open_subkey_with_flags(dir, KEY_READ | KEY_WRITE | KEY_WOW64_32KEY)
        .and_then(|parent| parent.delete_subkey_all(leaf))
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r.context("兼容注册表清理失败，请重新尝试恢复"),
    }
}

pub fn namespace(root: &Path) -> String {
    format!(
        r"HKCU\Software\NeuralFrame\Legacy\{}",
        &hash(path_key(root))[..32]
    )
}
