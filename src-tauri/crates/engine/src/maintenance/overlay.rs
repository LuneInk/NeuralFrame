//! Native overlay library. Imports are data only. Test installs own one
//! uniquely named file alongside an EXE and never modify the game loader.
mod game;
mod native;
mod records;
#[cfg(test)]
mod tests;
pub use game::{attach, cleanup_missing, complete_feeder_config, prepare};
pub use native::{Native, builtin_ready, read_native};
pub use records::installation_id;

use super::*;
use crate::{
    components::{hash, path_key},
    library::{real_path, recorded_directory, recorded_spelling},
    storage::{self, journal::JournalError, transaction::Transaction},
};
use anyhow::{Result, anyhow, bail, ensure};
use records::{destination, directory, publish_new};
use std::{fs, io, path::PathBuf};

fn present(file: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(file) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
fn verify(entry: &Value) -> Result<()> {
    ensure!(
        entry["id"] == read_native(path(&entry["file"]))?.sha256,
        "Overlay changed since import. Import it again."
    );
    Ok(())
}
#[derive(Clone)]
pub struct Library {
    base: PathBuf,
    builtin: PathBuf,
    forbidden: Vec<PathBuf>,
}
struct Install {
    record: Value,
    data: Option<Vec<u8>>,
    register: bool,
}
impl Library {
    pub fn new(profile: &Path, builtin: &Path, forbidden: &[PathBuf]) -> Self {
        Self {
            base: profile.join("overlay-library"),
            builtin: builtin.to_owned(),
            forbidden: forbidden.to_owned(),
        }
    }
    fn builtin(&self) -> Value {
        let mut entry = json!({"id":"builtin","name":"NeuralFrame","builtin":true,"architecture":64,
            "ready":false,"sha256":null,"file":self.builtin,
            "description":"Compact in-game panel for RenoDX, Feeder and ReShade. Keep NeuralFrame open and press the configured hotkey (F8 by default)."});
        match read_native(&self.builtin) {
            Ok(binary) => {
                entry["ready"] = json!(true);
                entry["sha256"] = json!(binary.sha256);
            }
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .is_some_and(|err| err.kind() == io::ErrorKind::NotFound) => {}
            Err(e) => entry["error"] = json!(e.to_string()),
        }
        entry
    }
    pub fn resolve(&self, id: &str) -> Result<Value> {
        if id == "builtin" {
            return Ok(self.builtin());
        }
        let entry = self.custom(id)?;
        verify(&entry)?;
        Ok(entry)
    }
    pub fn add(&self, source: &Path) -> Result<Value> {
        let binary = read_native(source)?;
        directory(&self.entries())?;
        let id = binary.sha256;
        let bits = binary.architecture;
        let file = self.entries().join(format!("{id}.addon{bits}"));
        let entry = json!({"id":id,"name":basename(source),
            "description":"Custom native ReShade add-on. Only install code from a developer you trust.",
            "architecture":bits,"sha256":id,"ready":true});
        if !present(&file)? {
            publish_new(&file, &binary.data)?;
        } else if !read_native(&file).is_ok_and(|b| b.sha256 == id) {
            storage::atomic_write(&file, &binary.data, true)?;
        }
        // Explicit reimport may repair our own metadata, never a game file.
        if !self.custom(&id).is_ok_and(|r| r["architecture"] == bits) {
            storage::atomic_write(
                &self.entries().join(format!("{id}.json")),
                &serde_json::to_vec(&entry)?,
                true,
            )?;
        }
        Ok(entry)
    }
    pub fn remove(&self, id: &str) -> Result<()> {
        let entry = self.custom(id)?;
        ensure!(
            !self
                .records(Some(&mut vec![]))?
                .iter()
                .any(|r| r["overlayId"] == id),
            "Remove this overlay from its test game first."
        );
        let file = path(&entry["file"]);
        if present(file)? {
            fs::remove_file(file)?;
        }
        fs::remove_file(self.entries().join(format!("{id}.json")))?;
        Ok(())
    }
    fn plan(
        &self,
        id: &str,
        exe: &Path,
        known: Option<u64>,
        expected: Option<&str>,
        tx: Option<&Transaction>,
    ) -> Result<Install> {
        let entry = self.resolve(id)?;
        ensure!(entry["ready"] == true, "Build the overlay add-on first.");
        let binary = read_native(path(&entry["file"]))?;
        let sha = &binary.sha256;
        ensure!(
            expected.is_none_or(|expected| expected == sha) && entry["sha256"] == *sha,
            "Overlay changed since import. Import it again."
        );
        ensure!(
            native::regular(exe)?,
            "Expected a regular Windows executable."
        );
        let bits = match known {
            Some(n) => n,
            None => native::exe_bits(exe)?,
        };
        ensure!(matches!(bits, 32 | 64), "Invalid executable architecture.");
        ensure!(
            binary.architecture == bits,
            "Overlay and executable architectures do not match."
        );
        let parent = exe
            .parent()
            .ok_or_else(|| anyhow!("Invalid installation directory."))?;
        let physical =
            real_path(parent).ok_or_else(|| anyhow!("Invalid installation directory."))?;
        // A short name must never make a protected directory eligible.
        let actual = PathBuf::from(path_key(&physical));
        ensure!(
            !self.forbidden.iter().any(|base| {
                actual.starts_with(path_key(base))
                    || real_path(base).is_some_and(|full| actual.starts_with(path_key(&full)))
            }),
            "The main app and toolchain directories cannot be overlay targets."
        );
        let dir = recorded_spelling(parent, physical);
        let key = path_key(&dir);
        let exists = |file: &Path| tx.map_or_else(|| file.exists(), |t| t.exists(file));
        let rows = self.records(Some(&mut vec![]))?;
        let mut same = rows
            .iter()
            .filter(|r| path_key(path(&r["directory"])) == key);
        ensure!(
            !same
                .clone()
                .any(|r| r["overlayId"] == id && r["sha256"] != *sha && exists(path(&r["file"]))),
            "Remove the previous test overlay before installing a new build."
        );
        let old = same.find(|r| r["sha256"] == *sha);
        let record_id = installation_id(&dir, sha);
        let dest = destination(&dir, sha, bits);
        let record = if let Some(old) = old {
            ensure!(
                old["architecture"] == bits && path_key(path(&old["file"])) == path_key(&dest),
                "Invalid installation record."
            );
            old.clone()
        } else {
            ensure!(
                !present(&self.receipt(&record_id))?,
                "Invalid installation record."
            );
            json!({"id":record_id,"file":dest,"overlayId":id,"name":entry["name"],"directory":dir,
                "architecture":bits,"sha256":sha})
        };
        let data = if exists(&dest) {
            ensure!(
                old.is_some(),
                "An untracked or modified overlay already exists."
            );
            let current = match tx {
                Some(tx) => tx.digest(&dest)?,
                None => read_native(&dest)?.sha256,
            };
            ensure!(
                current == *sha,
                "Installed overlay was modified. Nothing was overwritten."
            );
            None
        } else {
            Some(binary.data)
        };
        Ok(Install {
            record,
            data,
            register: old.is_none(),
        })
    }
    pub fn install(&self, id: &str, exe: &Path) -> Result<Value> {
        let plan = self.plan(id, exe, None, None, None)?;
        let file = path(&plan.record["file"]);
        if let Some(bytes) = &plan.data {
            publish_new(file, bytes)?;
        }
        if plan.register
            && let Err(e) = self.register(&plan.record)
        {
            if plan.data.is_some()
                && read_native(file).is_ok_and(|b| plan.record["sha256"] == b.sha256)
            {
                fs::remove_file(file)?;
            }
            return Err(e);
        }
        Ok(plan.record)
    }
}
