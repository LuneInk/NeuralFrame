//! Game-local access checks. A directory probe owns only the handle obtained
//! through create_new. Replacement probes must never truncate a game file.
mod checks;
pub use checks::can_write;
mod process;
use super::{checked_child, is_redirect, replace, verify_parents};
pub use checks::{WriteTarget, check_writes, collect_targets, target_hints};
pub use process::{assert_game_closed, game_images_in_use};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

fn unsafe_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "unsafe target directory")
}

/// The caller supplies the path of a fictitious child (".probe"). Resolve
/// every existing component before looking for a writable ancestor.
pub fn existing_parent(root: &Path, child: &str) -> io::Result<PathBuf> {
    let path = checked_child(root, child)?;
    let mut parent = path.parent().ok_or_else(unsafe_path)?;
    loop {
        match fs::symlink_metadata(parent) {
            Ok(meta) if meta.is_dir() && !is_redirect(&meta) => return Ok(parent.to_path_buf()),
            Ok(_) => return Err(unsafe_path()),
            Err(e) if e.kind() == io::ErrorKind::NotFound && parent != root => {
                parent = parent.parent().ok_or_else(unsafe_path)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(unsafe_path()),
            Err(e) => return Err(e),
        }
    }
}

pub fn replacement(file: &Path) -> io::Result<()> {
    verify_parents(
        file.parent()
            .filter(|p| p.is_absolute())
            .ok_or_else(unsafe_path)?,
    )?;
    let meta = fs::symlink_metadata(file)?;
    if is_redirect(&meta) {
        return Err(unsafe_path());
    }
    // These two cases are handled specially by replacement itself. Trying a
    // write handle would incorrectly reject the safe hard-link rename path.
    if meta.is_file() && !meta.permissions().readonly() && !replace::linked(file)? {
        File::options().read(true).write(true).open(file)?;
    }
    Ok(())
}

pub struct WriteProbe {
    path: PathBuf,
    file: Option<File>,
    removed: bool,
}

impl WriteProbe {
    pub fn create(path: PathBuf) -> io::Result<Self> {
        let parent = path
            .parent()
            .filter(|p| p.is_absolute())
            .ok_or_else(unsafe_path)?;
        let suffix = path
            .file_name()
            .and_then(|v| v.to_str())
            .and_then(|name| name.strip_prefix(".dlss5_write_test_"))
            .filter(|id| !id.is_empty())
            .ok_or_else(unsafe_path)?;
        if !suffix.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
            return Err(unsafe_path());
        }
        verify_parents(parent)?;
        let file = File::create_new(&path)?;
        Ok(Self {
            path,
            file: Some(file),
            removed: false,
        })
    }

    pub fn write(&mut self) -> io::Result<()> {
        self.file.as_mut().ok_or_else(unsafe_path)?.write_all(b"x")
    }

    /// The owner performs one retry for sharing violations. After successful
    /// removal this object can never claim a subsequent file under that name.
    pub fn remove(&mut self) -> io::Result<()> {
        self.file.take();
        if !self.removed {
            verify_parents(self.path.parent().ok_or_else(unsafe_path)?)?;
            match fs::remove_file(&self.path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => self.removed = true,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    #[test]
    fn probe_owns_only_a_successful_exclusive_create() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join(".dlss5_write_test_ab-12");
        let mut probe = WriteProbe::create(file.clone()).unwrap();
        assert!(WriteProbe::create(file.clone()).is_err());
        probe.write().unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"x");
        probe.remove().unwrap();
        fs::write(&file, b"unrelated").unwrap();
        probe.remove().unwrap();
        assert_eq!(fs::read(file).unwrap(), b"unrelated");
        assert!(WriteProbe::create(root.join("settings.ini")).is_err());
    }

    #[test]
    fn locked_replacement_is_probed_without_modifying_it_or_its_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("addon.asi");
        fs::write(&file, b"unchanged").unwrap();
        let lock = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&file)
            .unwrap();
        assert_eq!(replacement(&file).unwrap_err().raw_os_error(), Some(32));
        drop(lock);
        replacement(&file).unwrap();
        fs::hard_link(&file, root.join("linked.asi")).unwrap();
        let _lock = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&file)
            .unwrap();
        replacement(&file).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"unchanged");
        assert_eq!(existing_parent(root, r"Bin\Missing\.probe").unwrap(), root);
        assert!(existing_parent(root, r"..\.probe").is_err());
        assert!(existing_parent(root, r"addon.asi\.probe").is_err());
    }
}
