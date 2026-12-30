//! Receipt names bind an absolute directory to the full file hash. Paths
//! for managed files are always rebuilt from validated data, never accepted
//! from a renderer or from an arbitrary "file" property in a JSON record.
use super::*;
use std::io::{Read, Write};
use tempfile::NamedTempFile;

pub fn installation_id(dir: &Path, sha: &str) -> String {
    hash(format!("{}{sha}", dir.to_string_lossy().to_lowercase()))
}
fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
pub(super) fn check(id: &str) -> Result<()> {
    ensure!(valid_id(id), "Invalid overlay ID.");
    Ok(())
}
pub(super) fn directory(dir: &Path) -> Result<()> {
    let invalid = || anyhow!("Linked library directories are not allowed.");
    storage::verify_parents(dir).map_err(|_| invalid())?;
    fs::create_dir_all(dir)?;
    let real = recorded_directory(dir).ok_or_else(invalid)?;
    ensure!(
        path_key(&real) == path_key(dir),
        "Linked library directories are not allowed."
    );
    Ok(())
}
pub(super) fn publish_new(dest: &Path, bytes: &[u8]) -> Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| anyhow!("Missing parent directory."))?;
    storage::verify_parents(parent)?;
    let mut temporary = NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    storage::verify_parents(parent)?;
    temporary.persist_noclobber(dest).map_err(|e| e.error)?;
    Ok(())
}
fn parse(file: &Path) -> Result<Value> {
    const INVALID: &str = "Invalid overlay record.";
    storage::verify_parents(file.parent().ok_or_else(|| anyhow!(INVALID))?)?;
    ensure!(native::regular(file)?, INVALID);
    let input = fs::File::open(file)?;
    let mut buf = Vec::new();
    input.take(16385).read_to_end(&mut buf)?;
    ensure!(buf.len() <= 16384, INVALID);
    serde_json::from_slice(&buf).map_err(|_| anyhow!(INVALID))
}
fn ids(dir: &Path) -> Result<Vec<String>> {
    directory(dir)?;
    Ok(fs::read_dir(dir)?
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|entry| {
            let file = entry.file_name().into_string().ok()?;
            file.strip_suffix(".json")
                .filter(|id| valid_id(id))
                .map(String::from)
        })
        .collect())
}
pub(super) fn destination(dir: &Path, sha: &str, bits: u64) -> PathBuf {
    dir.join(format!("dlss5-lab-overlay-{}.addon{bits}", &sha[..16]))
}
impl Library {
    pub(super) fn entries(&self) -> PathBuf {
        self.base.join("entries")
    }
    pub(super) fn installs(&self) -> PathBuf {
        self.base.join("installs")
    }
    pub(super) fn receipt(&self, id: &str) -> PathBuf {
        self.installs().join(format!("{id}.json"))
    }
    pub(super) fn custom(&self, id: &str) -> Result<Value> {
        check(id)?;
        let mut entry = parse(&self.entries().join(format!("{id}.json")))?;
        let bits = entry["architecture"].as_u64().unwrap_or_default();
        ensure!(
            entry["id"] == id
                && entry["sha256"] == id
                && matches!(bits, 32 | 64)
                && !text(&entry["name"]).trim().is_empty()
                && entry["description"].is_string()
                && entry["ready"] == true
                && entry.get("builtin").is_none_or(|b| *b == false),
            "Invalid overlay record."
        );
        entry["file"] = json!(self.entries().join(format!("{id}.addon{bits}")));
        Ok(entry)
    }
    pub fn installation(&self, id: &str) -> Result<Value> {
        check(id)?;
        let mut record = parse(&self.receipt(id))?;
        let sha = text(&record["sha256"]);
        check(sha)?;
        let dir = path(&record["directory"]);
        let bits = record["architecture"].as_u64().unwrap_or_default();
        ensure!(
            dir.is_absolute() && matches!(bits, 32 | 64) && installation_id(dir, sha) == id,
            "Invalid installation record."
        );
        let file = destination(dir, sha, bits);
        record["id"] = json!(id);
        record["file"] = json!(file);
        Ok(record)
    }
    pub fn installed_records(&self) -> Result<Vec<Value>> {
        self.records(None)
    }
    pub(super) fn records(&self, mut errors: Option<&mut Vec<String>>) -> Result<Vec<Value>> {
        if !self.installs().try_exists()? {
            return Ok(vec![]);
        }
        let mut records = vec![];
        for id in ids(&self.installs())? {
            match self.installation(&id) {
                Ok(r) => records.push(r),
                Err(e) => {
                    if let Some(out) = &mut errors {
                        out.push(e.to_string())
                    } else {
                        return Err(e);
                    }
                }
            }
        }
        Ok(records)
    }
    pub fn list(&self) -> Result<Value> {
        directory(&self.base)?;
        directory(&self.installs())?;
        let builtin = self.builtin();
        let mut errors = vec![];
        if let Some(err) = builtin["error"].as_str() {
            errors.push(err.to_owned())
        }
        let mut overlays = vec![builtin];
        for id in ids(&self.entries())? {
            match self.custom(&id) {
                Err(e) => errors.push(e.to_string()),
                Ok(mut entry) => {
                    if let Err(e) = verify(&entry) {
                        entry["ready"] = json!(false);
                        errors.push(e.to_string())
                    }
                    overlays.push(entry);
                }
            }
        }
        for row in &mut overlays {
            row.as_object_mut().unwrap().remove("file");
        }
        let installations = self.records(Some(&mut errors))?;
        Ok(json!({"overlays":overlays,"installations":installations,"errors":errors}))
    }
    pub(super) fn register(&self, record: &Value) -> Result<()> {
        let id = text(&record["id"]);
        check(id)?;
        let mut body = record.clone();
        let map = body
            .as_object_mut()
            .ok_or_else(|| anyhow!("Invalid installation record."))?;
        map.remove("file");
        map.remove("id");
        directory(&self.installs())?;
        publish_new(&self.receipt(id), &serde_json::to_vec(&body)?)
    }
    pub fn forget_missing(&self, id: &str) -> Result<()> {
        check(id)?;
        let file = self.receipt(id);
        if !file.try_exists()? {
            return Ok(());
        }
        let record = self.installation(id)?;
        let dir = path(&record["directory"]);
        if !present(path(&record["file"]))? {
            ensure!(
                !dir.try_exists()?
                    || recorded_directory(dir).is_some_and(|p| path_key(&p) == path_key(dir)),
                "Installation directory changed."
            );
            fs::remove_file(file)?;
        }
        Ok(())
    }
    pub fn uninstall(&self, id: &str) -> Result<()> {
        let record = self.installation(id)?;
        let dir = path(&record["directory"]);
        if dir.try_exists()? {
            ensure!(
                recorded_directory(dir).is_some_and(|p| path_key(&p) == path_key(dir)),
                "Installation directory changed. Nothing was removed."
            );
            let file = path(&record["file"]);
            if present(file)? {
                ensure!(
                    record["sha256"] == read_native(file)?.sha256,
                    "Overlay was modified. Nothing was removed."
                );
                fs::remove_file(file)?;
            }
        }
        fs::remove_file(self.receipt(id))?;
        Ok(())
    }
}
