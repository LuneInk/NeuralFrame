//! Single-writer deployment transaction shared by game routes. Plans use the
//! same operations against a private view. Physical writes publish the first
//! snapshot and last intended hash before opening the destination.
mod manifest;
#[cfg(test)]
mod tests;
mod view;

use super::{
    journal::{
        self, JournalError,
        JournalError::{Invalid, Rejected, Unsafe},
        RecoveryOptions, child, key, rel_path,
    },
    replace, sha256, verify_parents,
};
pub use manifest::{migrate_off, original_path, set_installed_hash};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use view::{Change, Data};
pub type Result<T> = std::result::Result<T, JournalError>;

pub const BACKUP: &str = "_DLSS5_Backup";
pub const MANIFEST: &str = "_DLSS5_Backup/manifest.json";
pub const PENDING: &str = "_DLSS5_Backup/pending-switch.json";
pub const CHECKPOINT: &str = "_DLSS5_Backup/restore-checkpoint.json";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Open,
    Running,
    External,
    Closed,
}

type ExternalWork = Box<dyn FnOnce(&mut Transaction) -> Result<()> + Send>;
struct External {
    key: String,
    cleanup: Option<String>,
    work: ExternalWork,
}

pub struct Transaction {
    root: PathBuf,
    preview: bool,
    stage: Stage,
    folder: String,
    state: Value,
    captured: HashMap<String, usize>,
    unwritten: HashSet<String>,
    entries: Vec<Change>,
    order: HashMap<String, usize>,
    pub purposes: HashMap<PathBuf, String>,
    pub notices: Vec<String>,
    pub external_steps: Vec<Value>,
    pub install_risk: Value,
    pub settings_only: bool,
    pub install_target: Value,
    pub deployment_gpu: Value,
    pub component_selection: Value,
    pub component_remaining: Value,
    pub native_only_fg: bool,
    pub checked_writes: HashSet<String>,
    pub observed_target_exe: Option<PathBuf>,
    pub optional_dependencies: Vec<String>,
    pub dependencies: Vec<String>,
    pub reviewed_fallbacks: Option<Vec<String>>,
    pub reviewed_install: Value,
    pub(crate) reviewed_restore_choices: Value,
    pub(crate) reviewed_restore_records: Value,
    reviewed_inputs: HashMap<String, (PathBuf, Value)>,
    reviewed_exe: Option<(PathBuf, Value)>,
    pub recovered_sources: HashMap<String, String>,
    pub(super) wuwa_outputs: HashMap<String, Option<String>>,
    sources: HashMap<String, (PathBuf, u32, String)>,
    external: Vec<External>,
    before_commit: Vec<ExternalWork>,
    after_commit: Vec<Box<dyn FnOnce() -> Result<()> + Send>>,
    allow_checkpoint: bool,
}

fn interrupted() -> JournalError {
    JournalError::Interrupted("errBackendRecovery".into())
}
fn changed(rel: &str) -> JournalError {
    Rejected(
        "errPreviewChanged",
        format!("校验期间文件已变化，请重新检查：{rel}"),
    )
}

impl Transaction {
    pub fn begin(root: &Path, preview: bool) -> Result<Self> {
        Self::new(root, preview, false)
    }

    pub fn begin_restore(root: &Path, preview: bool) -> Result<Self> {
        Self::new(root, preview, true)
    }

    fn new(root: &Path, preview: bool, allow_checkpoint: bool) -> Result<Self> {
        if !root.is_absolute() || !root.is_dir() {
            return Err(Unsafe);
        }
        verify_parents(root)?;
        if !allow_checkpoint
            && (child(root, PENDING)?.try_exists()? || child(root, CHECKPOINT)?.try_exists()?)
        {
            return Err(interrupted());
        }
        let folder = format!("_DLSS5_Backup/.transactions/{}", Uuid::new_v4());
        let state = json!({"version":2,"folder":folder,"files":[],"dirs":[]});
        Ok(Self {
            root: root.to_owned(),
            preview,
            stage: Stage::Open,
            folder,
            state,
            captured: HashMap::new(),
            unwritten: HashSet::new(),
            entries: Vec::new(),
            order: HashMap::new(),
            purposes: HashMap::new(),
            notices: Vec::new(),
            external_steps: Vec::new(),
            install_risk: Value::Null,
            settings_only: false,
            install_target: Value::Null,
            deployment_gpu: Value::Null,
            component_selection: json!({}),
            component_remaining: json!({}),
            native_only_fg: false,
            checked_writes: HashSet::new(),
            observed_target_exe: None,
            optional_dependencies: Vec::new(),
            dependencies: Vec::new(),
            reviewed_fallbacks: None,
            reviewed_install: Value::Null,
            reviewed_restore_choices: Value::Null,
            reviewed_restore_records: Value::Null,
            reviewed_inputs: HashMap::new(),
            reviewed_exe: None,
            recovered_sources: HashMap::new(),
            wuwa_outputs: HashMap::new(),
            sources: HashMap::new(),
            external: Vec::new(),
            before_commit: Vec::new(),
            after_commit: Vec::new(),
            allow_checkpoint,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn preview(&self) -> bool {
        self.preview
    }
    pub fn notice(&mut self, message: impl Into<String>) {
        let message = message.into();
        if self.preview && !self.notices.contains(&message) {
            self.notices.push(message)
        }
    }
    pub fn optional_fallback(&mut self, dependency: &str, available: bool) -> Result<bool> {
        if self.preview {
            if !available
                && !self
                    .optional_dependencies
                    .iter()
                    .any(|item| item == dependency)
            {
                self.optional_dependencies.push(dependency.to_owned());
            }
            return Ok(!available);
        }
        let Some(fallbacks) = &self.reviewed_fallbacks else {
            return Ok(false);
        };
        if fallbacks.iter().any(|item| item == dependency) {
            return Ok(true);
        }
        if !available {
            return Err(Rejected(
                "errPreviewChanged",
                "组件缓存已变化，请重新预览。".into(),
            ));
        }
        Ok(false)
    }
    pub fn captured(&self) -> &Value {
        &self.state
    }

    /// Bind the rechecked inputs to the live transaction. A new executable,
    /// receipt or player edit can otherwise arrive after the last preview and
    /// be mistaken for part of the approved deployment.
    pub(crate) fn bind_reviewed_inputs(
        &mut self,
        rows: &[Value],
        receipt: &Value,
        observed: &Value,
    ) -> Result<()> {
        if self.preview || self.stage != Stage::Open {
            return Err(Invalid);
        }
        if let Some(rel) = observed[0].as_str() {
            self.reviewed_exe = Some((self.safe(rel)?, observed[1].clone()));
        }
        for row in rows.iter().filter(|row| row["scope"] == "game") {
            let rel = row["rel"].as_str().ok_or(Invalid)?;
            let path = self.safe(rel)?;
            self.reviewed_inputs
                .insert(key(&path), (path, row["before"]["sha256"].clone()));
        }
        let manifest = self.safe(MANIFEST)?;
        self.reviewed_inputs
            .insert(key(&manifest), (manifest, receipt.clone()));
        Ok(())
    }

    /// A new operation must never be mistaken for the interrupted operation
    /// that the user agreed to recover. A verified replay itself changes the
    /// files, so its pre-recovery hashes apply only before the replay.
    pub(super) fn check_recovery(&mut self) -> Result<bool> {
        let marker = self.safe(PENDING)?;
        if self.reviewed_restore_records.is_null() {
            return Ok(marker.try_exists()?);
        }
        let pending = !self.reviewed_restore_records[PENDING].is_null();
        self.assert_file_state(
            &self.safe(CHECKPOINT)?,
            &self.reviewed_restore_records[CHECKPOINT],
        )?;
        if pending {
            for (file, expected) in self.reviewed_inputs.values() {
                self.assert_file_state(file, expected)?;
            }
            self.reviewed_inputs.clear();
        } else if let Some((file, expected)) = self.reviewed_inputs.get(&key(&self.safe(MANIFEST)?))
        {
            self.assert_file_state(file, expected)?;
        }
        self.assert_file_state(&marker, &self.reviewed_restore_records[PENDING])?;
        Ok(pending)
    }
    /// The actual selection is private to the plan. The UI only displays a
    /// count, which can remain unchanged when the player picks another build.
    pub fn check_restore_choices(
        &self,
        current: impl FnOnce() -> anyhow::Result<Value>,
    ) -> anyhow::Result<()> {
        if !self.reviewed_restore_choices.is_null() && self.reviewed_restore_choices != current()? {
            return Err(Rejected(
                "errPreviewChanged",
                "待清除的组件选择已变化，请重新检查。".into(),
            )
            .into());
        }
        Ok(())
    }

    pub fn started(&self) -> bool {
        matches!(self.stage, Stage::Running | Stage::External)
    }
    pub fn rollback_available(&self) -> bool {
        self.stage == Stage::Running
    }
    #[cfg(test)]
    pub(crate) fn interrupt_for_test(mut self) {
        assert!(self.stage == Stage::Running);
        self.stage = Stage::Closed;
    }
    pub fn wuwa_output_matches(&self, file: &Path, sha: &str) -> bool {
        self.wuwa_outputs.get(&key(file)).and_then(Option::as_deref) == Some(sha)
    }

    /// Finish local metadata changes while the game journal can still roll
    /// back. This runs after sibling file work, including bulk overlay reset.
    pub(super) fn before_commit(
        &mut self,
        work: impl FnOnce(&mut Transaction) -> Result<()> + Send + 'static,
    ) {
        if !self.preview {
            self.before_commit.push(Box::new(work));
        }
    }

    /// Run only after the pending journal has been retired. Callers must
    /// persist any retryable external work in the active receipt first.
    pub fn after_commit(&mut self, work: impl FnOnce() -> Result<()> + Send + 'static) {
        if !self.preview {
            self.after_commit.push(Box::new(work))
        }
    }

    fn finish(&mut self) -> Result<()> {
        self.stage = Stage::Closed;
        for work in std::mem::take(&mut self.after_commit) {
            work()?
        }
        Ok(())
    }
    pub fn safe(&self, rel: &str) -> Result<PathBuf> {
        child(&self.root, rel)
    }
    pub fn relative(&self, file: &Path) -> Result<String> {
        let rel = rel_path(&self.root, file)?;
        let path = self.safe(&rel)?;
        rel_path(&self.root, &path)
    }

    fn publish(&self) -> Result<()> {
        if !self.preview {
            journal::publish_json(&self.safe(PENDING)?, &self.state)?;
        }
        Ok(())
    }

    /// Competing processes must not overwrite each other's pending marker.
    fn reserve(&self) -> Result<()> {
        let pending = self.safe(PENDING)?;
        journal::ensure_parent(&pending)?;
        let bytes = serde_json::to_vec_pretty(&self.state).map_err(|_| Invalid)?;
        match publish_vacant(&pending, &bytes) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(interrupted()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn start(&mut self) -> Result<()> {
        match self.stage {
            Stage::Open => (),
            Stage::Running => return Ok(()),
            _ => return Err(interrupted()),
        }
        let manifest = self.safe(MANIFEST)?;
        if (!self.allow_checkpoint && self.exists(&self.safe(CHECKPOINT)?))
            || (self.state.get("archiveRestore").is_some() && self.exists(&manifest))
        {
            return Err(interrupted());
        }
        if !self.preview {
            if let Some((exe, expected)) = &self.reviewed_exe {
                if self
                    .observed_target_exe
                    .as_ref()
                    .is_some_and(|path| key(path) != key(exe))
                {
                    return Err(changed(&self.relative(exe)?));
                }
                self.assert_file_state(exe, expected)?;
            }
            self.reserve()?;
        }
        self.stage = Stage::Running;
        self.capture_one(&manifest, None, false)
    }

    pub fn archive_restore(&mut self, reference: &Value) -> Result<()> {
        if self.stage != Stage::Open || !journal::valid_archive(reference, false) {
            return Err(Invalid);
        }
        if self.reviewed_restore_records.is_object()
            && self.reviewed_restore_records["archive"]
                != json!([reference["name"], reference["sha256"]])
        {
            return Err(changed(reference["name"].as_str().unwrap_or(MANIFEST)));
        }
        self.state["archiveRestore"] = reference.clone();
        Ok(())
    }

    pub fn record_restore_originals(&mut self, originals: &[Value], added: &[Value]) -> Result<()> {
        if originals.is_empty() && added.is_empty() {
            return Err(Invalid);
        }
        if !originals.is_empty() && !journal::valid_originals(&json!(originals)) {
            return Err(Invalid);
        }
        if !added.is_empty() {
            journal::valid_added(&self.root, &json!(added))?;
        }
        let mut seen = HashSet::new();
        for entry in originals {
            if !seen.insert(key(&self.safe(entry["rel"].as_str().ok_or(Invalid)?)?)) {
                return Err(Invalid);
            }
            self.safe(entry["backup"].as_str().ok_or(Invalid)?)?;
        }
        self.start()?;
        if self.state.get("archiveRestore").is_some() {
            if !originals.is_empty() {
                self.state["archiveRestore"]["originals"] = json!(originals);
            }
        } else {
            if !originals.is_empty() {
                self.state["restoreOriginals"] = json!(originals);
            }
            if !added.is_empty() {
                self.state["restoreAdded"] = json!(added);
            }
        }
        self.publish()
    }

    pub fn capture(&mut self, file: &Path, expected: Option<&str>) -> Result<()> {
        self.start()?;
        self.capture_one(file, expected, false)
    }

    fn capture_one(&mut self, file: &Path, expected: Option<&str>, deferred: bool) -> Result<()> {
        let rel = self.relative(file)?;
        let path = self.safe(&rel)?;
        let id = key(&path);
        if let Some(&index) = self.captured.get(&id) {
            if !deferred && !self.reviewed_inputs.contains_key(&id) {
                self.unwritten.remove(&id);
            }
            if let Some(hash) = expected
                && self.state["files"][index]["expected"] != hash
            {
                self.state["files"][index]["expected"] = json!(hash);
                self.publish()?;
            }
            return Ok(());
        }
        let index = self.captured.len();
        let slot = if self.preview {
            // A plan never materializes snapshots or creates a backup folder.
            let existed = self.exists(&path);
            let mut item = json!({"rel":rel,"existed":existed,"snapshot":format!("{}/{index}.bin",self.folder)});
            if existed {
                item["sha256"] = json!(self.digest(&path)?);
            }
            if let Some(hash) = expected {
                item["expected"] = json!(hash);
            }
            let missing = path
                .ancestors()
                .skip(1)
                .take_while(|dir| *dir != self.root && !self.exists(dir))
                .map(|dir| rel_path(&self.root, dir))
                .collect::<Result<Vec<_>>>()?;
            json!({"entry":item,"missing":missing})
        } else {
            journal::capture(&self.root, &rel, &self.folder, index as u32, expected)?
        };
        let reviewed = self.reviewed_inputs.get(&id).map(|(_, expected)| expected);
        if reviewed.is_some_and(|before| *before != slot["entry"]["sha256"]) {
            // Do not publish a rollback instruction for someone else's
            // newly created file. This snapshot has not entered the journal.
            if slot["entry"]["existed"] == true {
                let scratch = self.safe(slot["entry"]["snapshot"].as_str().ok_or(Invalid)?)?;
                let _ = journal::delete_file(&scratch);
            }
            return Err(changed(&rel));
        }
        for name in slot["missing"].as_array().ok_or(Invalid)? {
            if !self.state["removedDirs"]
                .as_array()
                .is_some_and(|dirs| dirs.contains(name))
            {
                let dirs = self.state["dirs"].as_array_mut().ok_or(Invalid)?;
                if !dirs.contains(name) {
                    dirs.push(name.clone());
                }
            }
        }
        self.state["files"]
            .as_array_mut()
            .ok_or(Invalid)?
            .push(slot["entry"].clone());
        if deferred || reviewed.is_some() {
            self.unwritten.insert(id.clone());
        }
        self.captured.insert(id, index);
        self.publish()
    }

    fn before(&self, path: &Path) -> Result<Data> {
        if !self.preview
            && let Some(index) = self.captured.get(&key(path))
        {
            let item = &self.state["files"][*index];
            if item["existed"] == true {
                return Ok(Data::File(
                    self.safe(item["snapshot"].as_str().ok_or(Invalid)?)?,
                ));
            }
            return Ok(Data::Removed);
        }
        self.data(path)
    }

    fn apply(
        &mut self,
        path: &Path,
        data: Data,
        source: Option<PathBuf>,
        exclusive: bool,
        atomic: bool,
    ) -> Result<()> {
        let id = key(path);
        let before = self.before(path)?;
        let reviewed = self.reviewed_inputs.get(&id).map(|(_, expected)| expected);
        let exclusive = exclusive || reviewed.is_some_and(Value::is_null);
        if let Some(expected) = reviewed {
            // Saving originals and publishing the receipt take time. Check
            // again at the first actual write, using create-new for additions.
            self.assert_file_state(path, expected)?;
        }
        if exclusive && self.exists(path) {
            if reviewed.is_some() {
                return Err(changed(&self.relative(path)?));
            }
            return Err(io::Error::from(io::ErrorKind::AlreadyExists).into());
        }
        if !matches!(data, Data::Removed) {
            self.create_parents(path)?;
        }
        let first = self.unwritten.remove(&id);
        if !self.preview {
            let outcome = match &data {
                Data::File(file) if exclusive => replace::copy_exclusive(file, path).map(|()| {
                    let _ = replace::make_writable(path);
                }),
                Data::File(file) => replace::copy_file(file, path, true, true),
                Data::Bytes(bytes) if exclusive && atomic => publish_vacant(path, bytes),
                Data::Bytes(bytes) if exclusive => replace::write_exclusive(path, bytes),
                Data::Bytes(bytes) if atomic => super::atomic_write(path, bytes, true),
                Data::Bytes(bytes) => replace::write_bytes(path, bytes),
                Data::Removed => journal::delete_file(path),
                Data::Directory => return Err(Unsafe),
            };
            if let Err(error) = outcome {
                if first && exclusive && error.kind() == io::ErrorKind::AlreadyExists {
                    let reviewed = self.reviewed_inputs.contains_key(&id);
                    self.unwritten.insert(id);
                    if reviewed {
                        return Err(changed(&self.relative(path)?));
                    }
                }
                return Err(error.into());
            }
            self.reviewed_inputs.remove(&id);
        }
        let after = if self.preview || matches!(data, Data::Removed) {
            data
        } else {
            Data::File(path.to_owned())
        };
        self.record(path, before, after, source);
        Ok(())
    }

    pub fn write(&mut self, file: &Path, bytes: &[u8]) -> Result<()> {
        self.write_inner(file, bytes, false)
    }

    pub fn write_vacant(&mut self, file: &Path, bytes: &[u8]) -> Result<()> {
        let path = self.safe(&self.relative(file)?)?;
        let data = Data::Bytes(bytes.into());
        self.assert_file_state(&path, &Value::Null)?;
        self.capture_guarded(&path, Some(&data.hash()?))?;
        self.apply(&path, data, None, true, false)
    }
    fn write_inner(&mut self, file: &Path, bytes: &[u8], atomic: bool) -> Result<()> {
        let path = self.safe(&self.relative(file)?)?;
        let data = Data::Bytes(bytes.into());
        self.capture(&path, Some(&data.hash()?))?;
        self.apply(&path, data, None, false, atomic)
    }
    pub fn write_json(&mut self, file: &Path, value: &Value) -> Result<()> {
        self.write_inner(
            file,
            &serde_json::to_vec_pretty(value).map_err(|_| Invalid)?,
            true,
        )
    }

    pub fn copy(&mut self, source: &Path, dest: &Path) -> Result<()> {
        let path = self.safe(&self.relative(dest)?)?;
        let data = self.data(source)?;
        self.capture(&path, Some(&data.hash()?))?;
        self.apply(&path, data, Some(source.to_owned()), false, false)
    }

    /// Only the in-process owner may skip a snapshot if a precondition fails
    /// before the write. Never let a persisted receipt claim that exemption.
    pub fn capture_guarded(&mut self, file: &Path, expected: Option<&str>) -> Result<()> {
        self.start()?;
        self.capture_one(file, expected, true)
    }

    pub fn guarded_copy(
        &mut self,
        source: &Path,
        dest: &Path,
        before: &Value,
        after: &str,
    ) -> Result<()> {
        let path = self.safe(&self.relative(dest)?)?;
        self.assert_file_state(&path, before)?;
        self.capture_guarded(&path, Some(after))?;
        self.assert_file_state(&path, before)?;
        self.apply(
            &path,
            self.data(source)?,
            Some(source.to_owned()),
            before.is_null(),
            false,
        )?;
        if self.digest(&path)? != after {
            return Err(interrupted());
        }
        Ok(())
    }

    pub fn guarded_remove(&mut self, file: &Path, before: &Value) -> Result<()> {
        let path = self.safe(&self.relative(file)?)?;
        self.assert_file_state(&path, before)?;
        if before.is_null() {
            return Ok(());
        }
        self.capture_guarded(&path, None)?;
        self.assert_file_state(&path, before)?;
        self.apply(&path, Data::Removed, None, false, false)
    }

    pub fn remove(&mut self, file: &Path) -> Result<()> {
        let path = self.safe(&self.relative(file)?)?;
        if !self.exists(&path) {
            return Ok(());
        }
        if !self.is_file(&path) {
            return Err(Unsafe);
        }
        self.capture(&path, None)?;
        self.apply(&path, Data::Removed, None, false, false)
    }

    pub fn remove_empty(&mut self, dir: &Path) -> Result<bool> {
        let rel = self.relative(dir)?;
        let path = self.safe(&rel)?;
        if !self.is_dir(&path) || !self.read_dir(&path)?.is_empty() {
            return Ok(false);
        }
        self.start()?;
        let name = json!(rel);
        if !["dirs", "removedDirs"]
            .iter()
            .any(|k| self.state[*k].as_array().is_some_and(|a| a.contains(&name)))
        {
            if self.state.get("removedDirs").is_none() {
                self.state["removedDirs"] = json!([]);
            }
            self.state["removedDirs"]
                .as_array_mut()
                .ok_or(Invalid)?
                .push(name);
            self.publish()?;
        }
        if !self.preview
            && let Err(error) = fs::remove_dir(&path)
        {
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::DirectoryNotEmpty
                    | io::ErrorKind::AlreadyExists
            ) {
                return Ok(false);
            }
            return Err(error.into());
        }
        self.record(&path, Data::Directory, Data::Removed, None);
        Ok(true)
    }

    pub fn defer_external(
        &mut self,
        name: &str,
        cleanup: Option<&str>,
        work: impl FnOnce() -> Result<()> + Send + 'static,
    ) -> Result<()> {
        self.defer_action(name, cleanup, move |_| work())
    }

    /// Registration cleanup needs the reviewed transaction's path and file
    /// view. Keeping that action on this transaction also avoids re-locking it.
    pub(super) fn defer_action(
        &mut self,
        name: &str,
        cleanup: Option<&str>,
        work: impl FnOnce(&mut Transaction) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        self.start()?;
        let entry = External {
            key: name.into(),
            cleanup: cleanup.map(str::to_owned),
            work: Box::new(work),
        };
        if let Some(prior) = self.external.iter_mut().find(|item| item.key == name) {
            *prior = entry;
        } else {
            self.external.push(entry);
        }
        Ok(())
    }

    fn retire(&mut self) -> Result<()> {
        fs::remove_file(self.safe(PENDING)?)?;
        self.stage = Stage::Closed;
        let _ = journal::cleanup(&self.root, &self.folder, self.captured.len() as u32);
        Ok(())
    }

    pub fn commit(&mut self) -> Result<()> {
        if self.stage == Stage::External || self.stage == Stage::Closed {
            return Err(interrupted());
        }
        for finalize in std::mem::take(&mut self.before_commit) {
            finalize(self)?;
        }
        if self.preview || self.stage == Stage::Open {
            return self.finish();
        }
        if !self.external.is_empty() {
            let receipt = journal::handoff(&self.root, None)?;
            for field in ["manifestSha256", "originalSha256"] {
                self.state[field] = receipt[field].clone();
            }
            self.state["phase"] = json!("external-commit");
            self.state["cleanup"] = json!(
                self.external
                    .iter()
                    .filter_map(|item| item.cleanup.as_ref())
                    .collect::<Vec<_>>()
            );
            self.publish()?;
            self.stage = Stage::External;
            for step in std::mem::take(&mut self.external) {
                (step.work)(self)?;
                if let Some(cleanup) = step.cleanup {
                    self.state["cleanup"]
                        .as_array_mut()
                        .ok_or(Invalid)?
                        .retain(|item| *item != cleanup);
                    self.publish()?;
                }
            }
        }
        self.retire()?;
        self.finish()
    }

    pub fn rollback(&mut self) -> Result<()> {
        match self.stage {
            Stage::External => return Err(interrupted()),
            Stage::Closed => return Ok(()),
            _ => (),
        }
        let started = self.started();
        self.stage = Stage::Closed;
        if started && !self.preview {
            let options = RecoveryOptions {
                verify_rollback: true,
                preserve: true,
                unwritten: std::mem::take(&mut self.unwritten),
                ..Default::default()
            };
            let result = journal::recover(&self.root, &options, "")?;
            if result.get("result").is_none() {
                return Err(interrupted());
            }
            self.retire()?;
        }
        Ok(())
    }
}

fn publish_vacant(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    verify_parents(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    verify_parents(parent)?;
    tmp.persist_noclobber(path).map(|_| ()).map_err(|e| e.error)
}

impl Drop for Transaction {
    fn drop(&mut self) {
        // Call rollback explicitly to report failures. On unwinding this
        // fallback leaves the durable marker in place if repair is blocked.
        if self.stage == Stage::Running {
            let _ = self.rollback();
        }
    }
}
