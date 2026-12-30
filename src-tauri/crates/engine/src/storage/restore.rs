//! Recover only provably managed files from retired manifests. A matching
//! sibling, name or version cannot authorize the replacement of a user edit.
mod archive;
mod coordinator;
mod external;
mod files;
mod ownership;
#[cfg(test)]
mod tests;
use super::{
    journal::{self, JournalError, child, key},
    optiscaler,
    transaction::{BACKUP, CHECKPOINT, PENDING, Transaction, migrate_off, original_path},
};
use anyhow::Result;
pub use archive::{recoverable_manifest, verified_archive};
pub use coordinator::{run, run_with_finish};
pub use files::{RestoreOptions, checked_original_hash, restore_files};
pub use ownership::check_consumer;
pub(crate) use ownership::encore as check_encore_files;
pub(crate) use ownership::opti as check_opti_files;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

pub fn has_pending_recovery(root: &Path) -> bool {
    [PENDING, CHECKPOINT]
        .iter()
        .any(|rel| root.join(rel).exists())
}

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn interrupted(message: impl Into<String>) -> anyhow::Error {
    JournalError::Interrupted(message.into()).into()
}
fn invalid() -> anyhow::Error {
    JournalError::Invalid.into()
}
