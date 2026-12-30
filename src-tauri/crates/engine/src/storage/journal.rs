//! Windows deployment journal. Receipt paths are always resolved relative to
//! a separately selected game; external registrations stay with their owners.
//! We intentionally keep the on-disk v1/v2 JSON used by the Electron build.
mod checkpoint;
mod originals;
#[cfg(test)]
mod tests;

use super::{
    atomic_write, checked_child, replace, sha256, transaction::Transaction, verify_parents,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

pub(super) use checkpoint::committed;
pub use checkpoint::{commit_checkpoint, read_checkpoint, remove_copies, verify_checkpoint};
pub(super) use originals::installed;
pub use originals::{handoff, previous_executable};

const BACKUP: &str = "_DLSS5_Backup";
const PENDING: &str = "_DLSS5_Backup/pending-switch.json";
const MANIFEST: &str = "_DLSS5_Backup/manifest.json";
const TRANSACTIONS: &str = "_DLSS5_Backup/.transactions/";
const RECOVERY: &str = "_DLSS5_Backup/recovery-copies";
const CHECKPOINT: &str = "_DLSS5_Backup/restore-checkpoint.json";

#[derive(Debug)]
pub enum JournalError {
    Invalid,
    Unsafe,
    Interrupted(String),
    Rejected(&'static str, String),
    Io(io::Error),
}
use JournalError::{Invalid, Unsafe};

impl From<io::Error> for JournalError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl JournalError {
    pub fn code(&self) -> &'static str {
        match self {
            Invalid => "errBackupInvalid",
            Unsafe => "errUnsafeTarget",
            Self::Interrupted(_) => "errBackendRecovery",
            Self::Rejected(code, _) => code,
            Self::Io(e) => match e.kind() {
                _ if matches!(e.raw_os_error(), Some(32 | 33)) => "EBUSY",
                io::ErrorKind::PermissionDenied => "EACCES",
                io::ErrorKind::NotFound => "ENOENT",
                io::ErrorKind::AlreadyExists => "EEXIST",
                io::ErrorKind::InvalidInput => "errUnsafeTarget",
                io::ErrorKind::InvalidData => "errPreviewChanged",
                io::ErrorKind::StorageFull => "ENOSPC",
                _ => "EIO",
            },
        }
    }
}

impl std::fmt::Display for JournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Invalid => f.write_str("errBackupInvalid"),
            Unsafe => f.write_str("errUnsafeTarget"),
            Self::Interrupted(message) | Self::Rejected(_, message) => f.write_str(message),
            Self::Io(error) => error.fmt(f),
        }
    }
}
impl std::error::Error for JournalError {}

type Result<T> = std::result::Result<T, JournalError>;

fn interrupted(message: impl Into<String>) -> JournalError {
    JournalError::Interrupted(message.into())
}
fn incomplete() -> JournalError {
    interrupted("errBackendRecovery")
}
fn string(value: &Value) -> Result<&str> {
    value.as_str().filter(|s| !s.is_empty()).ok_or(Invalid)
}
fn list(value: &Value) -> Result<&[Value]> {
    value.as_array().map(Vec::as_slice).ok_or(Invalid)
}
fn optional_list(value: &Value) -> Result<&[Value]> {
    if value.is_null() {
        Ok(&[])
    } else {
        list(value)
    }
}
fn present(value: &Value, name: &str) -> bool {
    value.get(name).is_some()
}
fn matches_keys(value: &Value, names: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|o| o.len() == names.len() && names.iter().all(|key| o.contains_key(*key)))
}
pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9' | b'-'))
}
pub(super) fn valid_hash(value: &Value) -> bool {
    value.as_str().is_some_and(|hash| {
        hash.len() == 64 && hash.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
    })
}
pub(super) fn valid_archive_name(name: &str) -> bool {
    name == "manifest.json.done"
        || name
            .strip_prefix("manifest.json.done-")
            .is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
            })
}
pub(super) fn valid_archive(reference: &Value, with_originals: bool) -> bool {
    let schema = matches_keys(reference, &["name", "sha256"])
        || (with_originals
            && matches_keys(reference, &["name", "sha256", "originals"])
            && valid_originals(&reference["originals"]));
    schema
        && reference["name"].as_str().is_some_and(valid_archive_name)
        && valid_hash(&reference["sha256"])
}
pub(super) fn valid_originals(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        !items.is_empty()
            && items.iter().all(|item| {
                (matches_keys(item, &["rel", "backup", "sha256"])
                    || (matches_keys(item, &["rel", "backup", "sha256", "deployedSha256"])
                        && valid_hash(&item["deployedSha256"])))
                    && string(&item["rel"]).is_ok()
                    && string(&item["backup"]).is_ok()
                    && valid_hash(&item["sha256"])
            })
    })
}

pub(super) fn valid_added(root: &Path, value: &Value) -> Result<()> {
    let items = list(value)?;
    let mut seen = HashSet::new();
    if items.is_empty() {
        return Err(Invalid);
    }
    for item in items {
        if !matches_keys(item, &["rel", "sha256"])
            || !(item["sha256"].is_null() || valid_hash(&item["sha256"]))
            || !seen.insert(key(&target(root, &item["rel"])?))
        {
            return Err(Invalid);
        }
    }
    Ok(())
}

// Match the JS path.resolve + path.relative contract for old receipts which
// used both separators. Never accept a path above the game, even transiently.
pub(super) fn normalize(rel: &str) -> Result<String> {
    if rel.starts_with(['/', '\\']) || rel.contains([':', '\0']) {
        return Err(Unsafe);
    }
    let mut parts = Vec::new();
    for part in rel.split(['/', '\\']) {
        match part {
            "" | "." => (),
            ".." => {
                parts.pop().ok_or(Unsafe)?;
            }
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return Err(Unsafe);
    }
    Ok(parts.join("\\"))
}
pub(super) fn child(root: &Path, rel: &str) -> Result<PathBuf> {
    checked_child(root, &normalize(rel)?).map_err(|e| {
        if e.kind() == io::ErrorKind::InvalidInput {
            Unsafe
        } else {
            e.into()
        }
    })
}
fn target(root: &Path, rel: &Value) -> Result<PathBuf> {
    child(root, rel.as_str().ok_or(Unsafe)?)
}
pub(super) fn key(file: &Path) -> String {
    file.to_string_lossy().replace('/', "\\").to_lowercase()
}
pub(super) fn rel_path(root: &Path, file: &Path) -> Result<String> {
    Ok(file
        .strip_prefix(root)
        .map_err(|_| Unsafe)?
        .to_string_lossy()
        .into_owned())
}
fn folder_id(folder: &str) -> Result<&str> {
    folder
        .strip_prefix(TRANSACTIONS)
        .filter(|v| valid_id(v))
        .ok_or(Invalid)
}
pub(super) fn ensure_parent(file: &Path) -> Result<()> {
    let dir = file.parent().ok_or(Unsafe)?;
    verify_parents(dir)?;
    fs::create_dir_all(dir)?;
    verify_parents(dir)?;
    Ok(())
}
fn hash_matches(file: &Path, value: &Value) -> Result<bool> {
    Ok(file.is_file() && valid_hash(value) && sha256(file)? == *value)
}
fn read_json(file: &Path) -> Result<Value> {
    serde_json::from_slice(&fs::read(file)?).map_err(|_| Invalid)
}
pub(super) fn publish_json(file: &Path, value: &Value) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|_| Invalid)?;
    atomic_write(file, &bytes, true)?;
    Ok(())
}
pub(super) fn delete_file(file: &Path) -> io::Result<()> {
    // CopyFileW preserves the read-only bit of original game files.
    if file.is_file() {
        let _ = replace::make_writable(file);
    }
    fs::remove_file(file)
}

/// Materialize one rollback slot, preserving the original attributes. The
/// transaction serializes captures and publishes the returned entry before
/// allowing a writer through. No failed exclusive create confers ownership.
pub fn capture(
    root: &Path,
    rel: &str,
    folder: &str,
    index: u32,
    expected: Option<&str>,
) -> Result<Value> {
    folder_id(folder)?;
    let path = child(root, rel)?;
    let mut missing = Vec::new();
    for dir in path.ancestors().skip(1).take_while(|p| *p != root) {
        if !dir.try_exists()? {
            missing.push(rel_path(root, dir)?);
        }
    }
    let existed = path.try_exists()?;
    if existed && !path.is_file() {
        return Err(Unsafe);
    }
    let snapshot = format!("{folder}/{index}.bin");
    let mut entry = json!({"rel":rel, "existed":existed, "snapshot":snapshot});
    if let Some(hash) = expected {
        entry["expected"] = json!(hash);
    }
    if existed {
        let dest = child(root, &snapshot)?;
        ensure_parent(&dest)?;
        replace::copy_exclusive(&path, &dest)?;
        let hash = match sha256(&dest) {
            Ok(value) => value,
            Err(e) => {
                let _ = delete_file(&dest);
                return Err(e.into());
            }
        };
        entry["sha256"] = json!(hash);
    }
    Ok(json!({"entry":entry, "missing":missing}))
}

/// Remove only numbered snapshot files and the now-empty transaction folder.
/// Preset markers and unrelated files in the same folder are never swept up.
pub fn cleanup(root: &Path, folder: &str, count: u32) -> Result<()> {
    folder_id(folder)?;
    for index in 0..count {
        let path = child(root, &format!("{folder}/{index}.bin"))?;
        if path.try_exists()? {
            delete_file(&path)?;
        }
    }
    let _ = fs::remove_dir(child(root, folder)?);
    Ok(())
}

/// Before modifying a single file, reject overlapping targets and slots,
/// incorrect phase transitions and missing or altered rollback data.
fn validate(root: &Path, state: &Value) -> Result<bool> {
    let version = state["version"].as_u64().ok_or(Invalid)?;
    let external = present(state, "phase");
    let archive = present(state, "archiveRestore");
    let originals = present(state, "restoreOriginals");
    let added = present(state, "restoreAdded");
    let folder = string(&state["folder"])?;
    folder_id(folder)?;
    if !matches!(version, 1 | 2)
        || (external && state["phase"] != "external-commit")
        || (!external
            && ["cleanup", "originalSha256", "manifestSha256"]
                .iter()
                .any(|name| present(state, name)))
        || ((archive || originals || added) && (version != 2 || external))
        || (archive && (originals || added || !valid_archive(&state["archiveRestore"], true)))
        || (originals && !valid_originals(&state["restoreOriginals"]))
    {
        return Err(Invalid);
    }
    if added {
        valid_added(root, &state["restoreAdded"])?;
    }
    let mut targets = HashSet::from([key(&child(root, PENDING)?)]);
    let manifest = key(&child(root, MANIFEST)?);
    let mut expect_manifest = false;
    for (index, item) in list(&state["files"])?.iter().enumerate() {
        let existed = item["existed"].as_bool().ok_or(Invalid)?;
        if item["snapshot"] != format!("{folder}/{index}.bin") {
            return Err(Invalid);
        }
        let file = target(root, &item["rel"])?;
        let copy = target(root, &item["snapshot"])?;
        let name = key(&file);
        if name == manifest {
            expect_manifest = existed;
        }
        if version == 2
            && ((index == 0 && name != manifest)
                || (present(item, "expected") && !valid_hash(&item["expected"]))
                || (!existed && present(item, "sha256")))
        {
            return Err(Invalid);
        }
        if !targets.insert(name) || !targets.insert(key(&copy)) {
            return Err(Invalid);
        }
        if (file.try_exists()? && !file.is_file()) || (!existed && copy.try_exists()?) {
            return Err(incomplete());
        }
        if existed && !copy.is_file() {
            return Err(interrupted("操作前的文件快照缺失。"));
        }
        if version == 2 && existed && !hash_matches(&copy, &item["sha256"])? {
            return Err(interrupted("文件快照与操作前记录的指纹不一致。"));
        }
    }
    for rel in list(&state["dirs"])?
        .iter()
        .chain(optional_list(&state["removedDirs"])?)
    {
        target(root, rel)?;
    }
    if archive {
        if expect_manifest {
            return Err(Invalid);
        }
        if child(root, MANIFEST)?.try_exists()? {
            return Err(interrupted("归档恢复与当前部署清单冲突，已保留两边现场。"));
        }
        let reference = &state["archiveRestore"];
        let path = archive_path(root, reference)?;
        if !hash_matches(&path, &reference["sha256"])? {
            return Err(interrupted("归档备份清单缺失或与中断记录不一致。"));
        }
        read_receipt(root, &path)?;
    }
    Ok(expect_manifest)
}

fn archive_path(root: &Path, reference: &Value) -> Result<PathBuf> {
    let name = string(&reference["name"])?;
    if !valid_archive_name(name) {
        return Err(Invalid);
    }
    child(root, &format!("{BACKUP}/{name}"))
}

pub(super) fn read_receipt(root: &Path, path: &Path) -> Result<Value> {
    let receipt = read_json(path).map_err(|_| incomplete())?;
    if receipt["version"] != 1 || string(&receipt["game"]["exe"]).is_err() {
        return Err(incomplete());
    }
    target(root, &receipt["game"]["exe"])?;
    for item in list(&receipt["replaced"]).map_err(|_| incomplete())? {
        target(root, &item["rel"])?;
    }
    for rel in list(&receipt["added"])
        .map_err(|_| incomplete())?
        .iter()
        .chain(optional_list(&receipt["addedDirs"]).map_err(|_| incomplete())?)
    {
        target(root, rel)?;
    }
    Ok(receipt)
}

fn preserve_change(
    root: &Path,
    state: &Value,
    item: &Value,
    preview: Option<&mut Transaction>,
) -> Result<()> {
    let path = target(root, &item["rel"])?;
    let rel = rel_path(root, &path)?;
    if rel
        .split('\\')
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case(BACKUP))
        || !path.try_exists()?
    {
        return Ok(());
    }
    let hash = sha256(&path)?;
    if state["version"] == 2
        && (hash == item["expected"]
            || (state["phase"] != "external-commit" && hash == item["sha256"]))
    {
        return Ok(());
    }
    if let Some(tx) = preview {
        tx.notice("有文件内容与中断记录不符或缺少校验信息。恢复前会先将当前版本另存并校验，副本保留在 _DLSS5_Backup/recovery-copies。");
        return Ok(());
    }
    let id = folder_id(string(&state["folder"])?)?;
    for n in 0..64 {
        let dir = if n == 0 {
            hash.clone()
        } else {
            format!("{hash}-{n}")
        };
        let copy = child(root, &format!("{RECOVERY}/{id}/{dir}/{rel}"))?;
        if copy.try_exists()? {
            if copy.is_file() && sha256(&copy)? == hash {
                return Ok(());
            }
            continue;
        }
        ensure_parent(&copy)?;
        replace::copy_exclusive(&path, &copy)?;
        if sha256(&copy)? != hash {
            return Err(incomplete());
        }
        return Ok(());
    }
    Err(incomplete())
}

/// Registration handoff is validated by the owning feature before this call.
/// Content-addressed copies are reused after another interruption.
pub fn preserve_changes(root: &Path, state: &Value) -> Result<()> {
    for item in list(&state["files"])? {
        preserve_change(root, state, item, None)?;
    }
    Ok(())
}

pub(super) fn preserve_external(tx: &mut Transaction, state: &Value) -> Result<()> {
    let root = tx.root().to_owned();
    for item in list(&state["files"])? {
        preserve_change(&root, state, item, tx.preview().then_some(&mut *tx))?;
    }
    Ok(())
}

#[derive(Default)]
pub struct RecoveryOptions {
    pub for_restore: bool,
    pub verify_rollback: bool,
    pub preserve: bool,
    /// This in-process set must never be reconstructed from the disk journal.
    pub unwritten: HashSet<String>,
}

/// Roll back local files in reverse order. Return an external-commit request
/// to the trusted registry/delta handlers instead of replaying arbitrary
/// actions. The caller retires the journal only after those handlers succeed.
pub fn recover(root: &Path, options: &RecoveryOptions, checkpoint_id: &str) -> Result<Value> {
    recover_in(root, options, checkpoint_id, None)
}

pub(super) fn restore_pending(tx: &mut Transaction, checkpoint_id: &str) -> Result<Value> {
    let root = tx.root().to_owned();
    let options = RecoveryOptions {
        for_restore: true,
        preserve: true,
        verify_rollback: true,
        ..Default::default()
    };
    if tx.preview() {
        recover_in(&root, &options, checkpoint_id, Some(tx))
    } else {
        recover(&root, &options, checkpoint_id)
    }
}

fn recover_in(
    root: &Path,
    options: &RecoveryOptions,
    checkpoint_id: &str,
    mut preview: Option<&mut Transaction>,
) -> Result<Value> {
    let pending = child(root, PENDING)?;
    if !pending.try_exists()? {
        return Ok(Value::Bool(false));
    }
    let state = read_json(&pending)?;
    let expect_manifest = validate(root, &state)?;
    let mut files = Vec::new();
    for item in list(&state["files"])? {
        if !options
            .unwritten
            .contains(&key(&target(root, &item["rel"])?))
        {
            files.push(item);
        }
    }
    if state["phase"] == "external-commit" {
        let mut external = state.clone();
        external["files"] = json!(files);
        return Ok(
            json!({"external":external, "folder":state["folder"], "count":list(&state["files"])?.len()}),
        );
    }
    let originals = originals::verify(root, &state, options.for_restore)?;
    if options.preserve {
        for item in &files {
            preserve_change(root, &state, item, preview.as_deref_mut())?;
        }
    }
    let mut result = json!({"expectManifest":expect_manifest});
    if options.for_restore && (!originals.is_empty() || present(&state, "restoreAdded")) {
        result["restoreCheckpoint"] =
            checkpoint::stage(root, &state, &originals, checkpoint_id, preview.is_none())?;
    }
    let manifest = key(&child(root, MANIFEST)?);
    let mut by_key = HashMap::new();
    for entry in &originals {
        by_key.insert(key(&target(root, &entry["rel"])?), entry);
    }
    for item in files.iter().rev() {
        let path = target(root, &item["rel"])?;
        if present(&state, "archiveRestore") && key(&path) == manifest {
            if path.try_exists()? {
                return Err(interrupted("归档恢复期间出现新的部署清单，已保留现场。"));
            }
            continue;
        }
        if let Some(bound) = by_key.get(&key(&path)) {
            originals::recheck(root, bound)?;
        }
        if let Some(tx) = preview.as_deref_mut() {
            let source = if item["existed"] == true {
                Some(target(root, &item["snapshot"])?)
            } else {
                None
            };
            tx.recovered(&path, source.as_deref(), false)?;
            continue;
        }
        if options.preserve {
            preserve_change(root, &state, item, None)?;
        }
        if item["existed"] == true {
            ensure_parent(&path)?;
            let copy = target(root, &item["snapshot"])?;
            // Revalidate after any intervening checkpoint or file work.
            if state["version"] == 2 && !hash_matches(&copy, &item["sha256"])? {
                return Err(interrupted("文件快照与操作前记录的指纹不一致。"));
            }
            replace::copy_file(&copy, &path, false, true)?;
        } else if path.try_exists()? {
            delete_file(&path)?;
        }
    }
    for rel in optional_list(&state["removedDirs"])? {
        let dir = target(root, rel)?;
        if let Some(tx) = preview.as_deref_mut() {
            tx.recovered(&dir, None, true)?
        } else {
            fs::create_dir_all(dir)?
        }
    }
    let mut dirs = list(&state["dirs"])?.to_vec();
    dirs.sort_by_key(|dir| std::cmp::Reverse(dir.as_str().map_or(0, str::len)));
    for rel in &dirs {
        let dir = target(root, rel)?;
        if let Some(tx) = preview.as_deref_mut() {
            if tx.read_dir(&dir).is_ok_and(|rows| rows.is_empty()) {
                tx.recovered(&dir, None, false)?
            }
        } else {
            let _ = fs::remove_dir(dir);
        }
    }
    if preview.is_none() && options.verify_rollback && state["version"] == 2 {
        for item in &files {
            let path = target(root, &item["rel"])?;
            if (item["existed"] == true && !hash_matches(&path, &item["sha256"])?)
                || (item["existed"] == false && path.try_exists()?)
            {
                return Err(interrupted("恢复后文件与快照不符，已保留恢复记录。"));
            }
        }
    }
    if present(&state, "archiveRestore") {
        let archive = &state["archiveRestore"];
        result["archiveRestore"] = json!({"name":archive["name"],"sha256":archive["sha256"]});
    }
    if !originals.is_empty() {
        result["restoreOriginals"] = json!(originals);
    }
    Ok(json!({"result":result, "folder":state["folder"], "count":list(&state["files"])?.len()}))
}
