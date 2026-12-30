//! Copy-on-write game view. Large DLL copies share immutable source paths,
//! generated configuration bytes stay in memory, including the active receipt.
use super::*;
use crate::library::version::Version;
use std::{ffi::OsString, sync::Arc};

#[derive(Clone)]
pub(super) enum Data {
    File(PathBuf),
    Bytes(Arc<[u8]>),
    Directory,
    Removed,
}

impl Data {
    pub(super) fn hash(&self) -> Result<String> {
        match self {
            Self::File(file) => Ok(sha256(file)?),
            Self::Bytes(bytes) => Ok(format!("{:x}", Sha256::digest(bytes))),
            Self::Directory => Err(Unsafe),
            Self::Removed => Err(io::Error::from(io::ErrorKind::NotFound).into()),
        }
    }

    fn info(&self, file: &Path) -> Result<Value> {
        let (size, version) = match self {
            Self::File(source) => {
                let version = if super::super::deployment::binary(&file.to_string_lossy()) {
                    Version::open(source).number().filter(|v| v != "0.0.0.0")
                } else {
                    None
                };
                (fs::metadata(source)?.len(), version)
            }
            Self::Bytes(bytes) => (bytes.len() as u64, None),
            Self::Directory | Self::Removed => return Ok(Value::Null),
        };
        Ok(json!({"size":size,"sha256":self.hash()?,"version":version}))
    }
}

pub(super) struct Change {
    pub file: PathBuf,
    pub before: Data,
    pub after: Data,
    pub source: Option<PathBuf>,
}

impl Transaction {
    fn staged(&self, file: &Path) -> Option<&Data> {
        if !self.preview {
            return None;
        }
        if let Some(index) = self.order.get(&key(file)) {
            return Some(&self.entries[*index].after);
        }
        for parent in file.ancestors().skip(1) {
            if let Some(index) = self.order.get(&key(parent))
                && matches!(self.entries[*index].after, Data::Removed)
            {
                return Some(&Data::Removed);
            }
        }
        None
    }

    pub(super) fn data(&self, file: &Path) -> Result<Data> {
        if let Some(data) = self.staged(file) {
            return Ok(data.clone());
        }
        match fs::symlink_metadata(file) {
            Ok(meta) if super::super::is_redirect(&meta) => Err(Unsafe),
            Ok(meta) if meta.is_file() => Ok(Data::File(file.to_path_buf())),
            Ok(meta) if meta.is_dir() => Ok(Data::Directory),
            Ok(_) => Err(Unsafe),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Data::Removed),
            Err(err) => Err(err.into()),
        }
    }

    /// Exposes a backing path only if the current bytes exist on disk.
    /// For generated files use read(), which also covers virtual buffers.
    pub fn effective(&self, file: &Path) -> Option<PathBuf> {
        match self.staged(file) {
            Some(Data::File(source)) => Some(source.clone()),
            Some(_) => None,
            None => file.is_file().then(|| file.to_path_buf()),
        }
    }

    pub fn exists(&self, file: &Path) -> bool {
        match self.staged(file) {
            Some(Data::Removed) => false,
            Some(_) => true,
            None => file.exists(),
        }
    }

    pub fn is_file(&self, file: &Path) -> bool {
        match self.staged(file) {
            Some(data) => matches!(data, Data::File(_) | Data::Bytes(_)),
            None => file.is_file(),
        }
    }

    pub fn is_dir(&self, file: &Path) -> bool {
        match self.staged(file) {
            Some(data) => matches!(data, Data::Directory),
            None => file.is_dir(),
        }
    }

    pub fn read(&self, file: &Path) -> Result<Vec<u8>> {
        match self.data(file)? {
            Data::Bytes(bytes) => Ok(bytes.to_vec()),
            Data::File(source) => Ok(fs::read(&source)?),
            Data::Directory => Err(Unsafe),
            Data::Removed => Err(io::Error::from(io::ErrorKind::NotFound).into()),
        }
    }

    pub fn read_json(&self, file: &Path) -> Result<Value> {
        serde_json::from_slice(&self.read(file)?).map_err(|_| Invalid)
    }

    pub fn digest(&self, file: &Path) -> Result<String> {
        self.data(file)?.hash()
    }

    pub fn read_dir(&self, dir: &Path) -> Result<Vec<PathBuf>> {
        if !self.is_dir(dir) {
            return Err(io::Error::from(io::ErrorKind::NotADirectory).into());
        }
        let mut names = std::collections::BTreeMap::<String, OsString>::new();
        if dir.is_dir() {
            for item in fs::read_dir(dir)? {
                let name = item?.file_name();
                names.insert(name.to_string_lossy().to_lowercase(), name);
            }
        }
        if self.preview {
            let parent = key(dir);
            for entry in &self.entries {
                if entry.file.parent().is_some_and(|p| key(p) == parent)
                    && let Some(name) = entry.file.file_name()
                {
                    let k = name.to_string_lossy().to_lowercase();
                    if matches!(entry.after, Data::Removed) {
                        names.remove(&k);
                    } else {
                        names.insert(k, name.to_owned());
                    }
                }
            }
        }
        Ok(names.into_values().map(|name| dir.join(name)).collect())
    }

    pub fn purpose(&mut self, file: &Path, purpose: &str) {
        self.purposes.insert(file.to_owned(), purpose.to_owned());
    }

    pub fn source(&self, file: &Path) -> Option<&Path> {
        self.order
            .get(&key(file))
            .and_then(|index| self.entries[*index].source.as_deref())
    }

    /// Simulate the existing pending journal before opening the new restore
    /// transaction. Recovery snapshots remain separate from planned writes.
    pub(in crate::storage) fn recovered(
        &mut self,
        file: &Path,
        source: Option<&Path>,
        dir: bool,
    ) -> Result<()> {
        if !self.preview || self.started() {
            return Err(Invalid);
        }
        let before = self.data(file)?;
        let after = if let Some(source) = source {
            self.recovered_sources.insert(key(file), key(source));
            Data::File(source.to_owned())
        } else if dir {
            Data::Directory
        } else {
            Data::Removed
        };
        self.record(file, before, after, source.map(Path::to_owned));
        Ok(())
    }

    pub fn changes(&self) -> Result<Vec<Value>> {
        self.entries
            .iter()
            .map(|item| {
                let directory = matches!(item.after, Data::Directory)
                    || (matches!(item.after, Data::Removed)
                        && matches!(item.before, Data::Directory));
                let before = item.before.info(&item.file)?;
                let after = item.after.info(&item.file)?;
                Ok(json!({"path":item.file,"source":item.source,
                "purpose":self.purposes.get(&item.file),
                "before":before,"after":after,"directory":directory}))
            })
            .collect()
    }

    /// External participants validate their own roots. Record only the
    /// proposed output in a dry run. Neither source nor destination is opened
    /// for writing until their deferred ownership checks run at commit.
    pub(crate) fn preview_external(
        &mut self,
        file: &Path,
        source: Option<&Path>,
        bytes: Option<&[u8]>,
    ) -> Result<()> {
        if !self.preview {
            return Err(Unsafe);
        }
        let before = self.data(file)?;
        let after = match (source, bytes) {
            (_, Some(bytes)) => Data::Bytes(Arc::from(bytes)),
            (Some(source), None) => Data::File(source.to_owned()),
            _ => Data::Removed,
        };
        self.record(file, before, after, source.map(Path::to_owned));
        Ok(())
    }

    pub(super) fn record(
        &mut self,
        file: &Path,
        before: Data,
        after: Data,
        source: Option<PathBuf>,
    ) {
        let id = key(file);
        if let Some(&index) = self.order.get(&id) {
            let item = &mut self.entries[index];
            item.file = file.to_owned();
            item.after = after;
            item.source = source;
        } else {
            self.order.insert(id, self.entries.len());
            self.entries.push(Change {
                file: file.to_owned(),
                before,
                after,
                source,
            });
        }
    }

    pub(super) fn create_parents(&mut self, file: &Path) -> Result<()> {
        let mut missing = Vec::new();
        for dir in file.ancestors().skip(1) {
            if dir == self.root {
                break;
            }
            if self.exists(dir) {
                if !self.is_dir(dir) {
                    return Err(Unsafe);
                }
                break;
            }
            missing.push(dir.to_path_buf());
        }
        for dir in missing.iter().rev() {
            self.record(dir, Data::Removed, Data::Directory, None);
        }
        if !self.preview {
            journal::ensure_parent(file)?;
        }
        Ok(())
    }
}
