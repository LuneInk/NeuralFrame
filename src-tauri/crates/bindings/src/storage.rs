//! Worker-pool adapter. The engine owns the filesystem operations. No
//! WebView command exposes these path-based primitives directly.
#![cfg(windows)]

use super::{failure, publication_failure};
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Buffer},
};
use napi_derive::napi;
use neuralframe_engine::storage::optiscaler;
use neuralframe_engine::storage::{
    deployment,
    journal::{self, JournalError, RecoveryOptions},
    preflight, replace,
};
use serde_json::Value;
use std::{
    io,
    path::{Path, PathBuf},
};

pub enum FileChange {
    Publish(PathBuf, PathBuf),
    Copy(PathBuf, PathBuf, bool, bool),
    CopyExclusive(PathBuf, PathBuf),
    Write(PathBuf, Vec<u8>, bool),
    MakeWritable(PathBuf),
}

#[napi]
pub fn optiscaler_releases() -> Result<String> {
    serde_json::to_string(optiscaler::releases())
        .map_err(|error| Error::from_reason(error.to_string()))
}

fn write_failure(err: io::Error) -> Error {
    match err.kind() {
        io::ErrorKind::InvalidInput => Error::from_reason("errUnsafeTarget: errUnsafeTarget"),
        io::ErrorKind::StorageFull => Error::from_reason(format!("ENOSPC: {err}")),
        _ => failure(err),
    }
}

#[napi]
pub struct WriteProbe(preflight::WriteProbe);

#[napi]
impl WriteProbe {
    #[napi]
    pub fn write(&mut self) -> Result<()> {
        self.0.write().map_err(write_failure)
    }

    #[napi]
    pub fn remove(&mut self) -> Result<()> {
        self.0.remove().map_err(write_failure)
    }
}

#[napi]
pub fn open_write_probe(file: String) -> Result<WriteProbe> {
    preflight::WriteProbe::create(file.into())
        .map(WriteProbe)
        .map_err(write_failure)
}

#[napi]
pub fn probe_replacement(file: String) -> Result<()> {
    preflight::replacement(Path::new(&file)).map_err(write_failure)
}

#[napi]
pub fn existing_write_parent(root: String, child: String) -> Result<String> {
    preflight::existing_parent(Path::new(&root), &child)
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(write_failure)
}

#[napi]
pub fn deployment_targets(root: String, rows: String) -> Result<String> {
    let invalid =
        || Error::from_reason("errPreviewChanged: 组件校验信息不完整或不一致，请重新预览。");
    let values = serde_json::from_str::<Vec<Value>>(&rows).map_err(|_| invalid())?;
    deployment::targets(Path::new(&root), &values)
        .map(|v| Value::Array(v).to_string())
        .map_err(|e| match e {
            JournalError::Invalid => invalid(),
            other => journal_failure(other),
        })
}

impl Task for FileChange {
    type Output = bool;
    type JsValue = bool;

    fn compute(&mut self) -> Result<bool> {
        match self {
            Self::Publish(source, dest) => {
                replace::publish_file(source, dest).map_err(publication_failure)?;
            }
            Self::Copy(source, dest, writable, clear) => {
                replace::copy_file(source, dest, *writable, *clear).map_err(write_failure)?;
            }
            Self::CopyExclusive(source, dest) => {
                replace::copy_exclusive(source, dest).map_err(write_failure)?;
            }
            Self::Write(dest, bytes, false) => {
                replace::write_bytes(dest, bytes).map_err(write_failure)?;
            }
            Self::Write(dest, bytes, true) => {
                replace::write_exclusive(dest, bytes).map_err(write_failure)?;
            }
            Self::MakeWritable(path) => return replace::make_writable(path).map_err(write_failure),
        }
        Ok(true)
    }
    fn resolve(&mut self, _env: Env, result: bool) -> Result<bool> {
        Ok(result)
    }
}

#[napi]
pub fn publish_file(source: String, dest: String) -> AsyncTask<FileChange> {
    AsyncTask::new(FileChange::Publish(source.into(), dest.into()))
}

#[napi]
pub fn replace_copy(
    source: String,
    dest: String,
    writable: bool,
    clear: bool,
) -> AsyncTask<FileChange> {
    AsyncTask::new(FileChange::Copy(
        source.into(),
        dest.into(),
        writable,
        clear,
    ))
}

#[napi]
pub fn copy_exclusive(source: String, dest: String) -> AsyncTask<FileChange> {
    AsyncTask::new(FileChange::CopyExclusive(source.into(), dest.into()))
}

#[napi]
pub fn replace_bytes(dest: String, bytes: Buffer, exclusive: bool) -> AsyncTask<FileChange> {
    AsyncTask::new(FileChange::Write(dest.into(), bytes.to_vec(), exclusive))
}

#[napi]
pub fn make_writable(path: String) -> AsyncTask<FileChange> {
    AsyncTask::new(FileChange::MakeWritable(path.into()))
}

fn journal_failure(error: JournalError) -> Error {
    match error {
        JournalError::Io(err) => write_failure(err),
        JournalError::Invalid => Error::from_reason("errBackupInvalid: errBackupInvalid"),
        JournalError::Unsafe => Error::from_reason("errUnsafeTarget: errUnsafeTarget"),
        JournalError::Rejected(code, message) => Error::from_reason(format!("{code}: {message}")),
        JournalError::Interrupted(message) => {
            Error::from_reason(format!("errBackendRecovery: {message}"))
        }
    }
}

enum Operation {
    VerifyTarget(String, String, bool, Option<String>),
    Capture {
        rel: String,
        folder: String,
        index: u32,
        expected: Option<String>,
    },
    Recover(RecoveryOptions, String),
    Cleanup(String, u32),
    Handoff(Option<String>),
    Preserve(String),
    Verify,
    Commit(String, String),
    RemoveCopies(String),
    PreviousExecutable,
}

pub struct JournalTask(PathBuf, Operation);

fn decode(text: &str) -> std::result::Result<Value, JournalError> {
    serde_json::from_str(text).map_err(|_| JournalError::Invalid)
}

impl JournalTask {
    fn run(&self) -> std::result::Result<Value, JournalError> {
        let root = &self.0;
        match &self.1 {
            Operation::VerifyTarget(rel, expected, after, intent) => Ok(deployment::verify_target(
                root,
                rel,
                expected,
                *after,
                intent.as_deref(),
            )),
            Operation::Capture {
                rel,
                folder,
                index,
                expected,
            } => journal::capture(root, rel, folder, *index, expected.as_deref()),
            Operation::Recover(options, id) => journal::recover(root, options, id),
            Operation::Cleanup(folder, count) => {
                journal::cleanup(root, folder, *count)?;
                Ok(Value::Null)
            }
            Operation::Handoff(data) => {
                journal::handoff(root, data.as_deref().map(decode).transpose()?.as_ref())
            }
            Operation::Preserve(data) => {
                journal::preserve_changes(root, &decode(data)?)?;
                Ok(Value::Null)
            }
            Operation::Verify => Ok(journal::verify_checkpoint(root)?.unwrap_or(Value::Null)),
            Operation::Commit(data, details) => {
                journal::commit_checkpoint(root, &decode(data)?, &decode(details)?)
            }
            Operation::RemoveCopies(data) => {
                journal::remove_copies(root, &decode(data)?)?;
                Ok(Value::Null)
            }
            Operation::PreviousExecutable => {
                Ok(serde_json::json!(journal::previous_executable(root)?))
            }
        }
    }
}

impl Task for JournalTask {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        self.run()
            .map(|value| value.to_string())
            .map_err(journal_failure)
    }
    fn resolve(&mut self, _env: Env, result: String) -> Result<String> {
        Ok(result)
    }
}

fn job(root: String, op: Operation) -> AsyncTask<JournalTask> {
    AsyncTask::new(JournalTask(root.into(), op))
}

#[napi]
pub fn verify_deployment_target(
    root: String,
    rel: String,
    expected: String,
    after: bool,
    intent: Option<String>,
) -> AsyncTask<JournalTask> {
    job(root, Operation::VerifyTarget(rel, expected, after, intent))
}

#[napi]
pub fn journal_capture(
    root: String,
    rel: String,
    folder: String,
    index: u32,
    expected: Option<String>,
) -> AsyncTask<JournalTask> {
    job(
        root,
        Operation::Capture {
            rel,
            folder,
            index,
            expected,
        },
    )
}

#[napi]
pub fn journal_recover(
    root: String,
    for_restore: bool,
    verify_rollback: bool,
    preserve: bool,
    unwritten: Vec<String>,
    id: String,
) -> AsyncTask<JournalTask> {
    let options = RecoveryOptions {
        for_restore,
        verify_rollback,
        preserve,
        unwritten: unwritten.into_iter().collect(),
    };
    job(root, Operation::Recover(options, id))
}

#[napi]
pub fn journal_cleanup(root: String, folder: String, count: u32) -> AsyncTask<JournalTask> {
    job(root, Operation::Cleanup(folder, count))
}

#[napi]
pub fn journal_handoff(root: String, state: Option<String>) -> AsyncTask<JournalTask> {
    job(root, Operation::Handoff(state))
}

#[napi]
pub fn journal_preserve(root: String, state: String) -> AsyncTask<JournalTask> {
    job(root, Operation::Preserve(state))
}

#[napi]
pub fn verify_checkpoint(root: String) -> AsyncTask<JournalTask> {
    job(root, Operation::Verify)
}

#[napi]
pub fn commit_checkpoint(root: String, data: String, details: String) -> AsyncTask<JournalTask> {
    job(root, Operation::Commit(data, details))
}

#[napi]
pub fn remove_checkpoint_copies(root: String, data: String) -> AsyncTask<JournalTask> {
    job(root, Operation::RemoveCopies(data))
}

#[napi]
pub fn previous_executable(root: String) -> AsyncTask<JournalTask> {
    job(root, Operation::PreviousExecutable)
}
