use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[cfg(windows)]
pub mod apply;
#[cfg(windows)]
pub mod backend;
#[cfg(windows)]
pub mod combined;
#[cfg(windows)]
pub mod deployment;
#[cfg(windows)]
pub mod encore;
#[cfg(windows)]
mod engine_package;
#[cfg(windows)]
pub mod journal;
#[cfg(windows)]
pub mod optiscaler;
#[cfg(windows)]
pub mod preflight;
#[cfg(windows)]
pub mod proof;
#[cfg(windows)]
pub mod registration;
#[cfg(windows)]
pub mod replace;
#[cfg(windows)]
pub mod restore;
#[cfg(windows)]
pub mod transaction;
#[cfg(windows)]
pub mod wuwa;

/// Hash a real file in bounded memory. The deployment layer compares the
/// digest with its reviewed manifest before committing a change.
pub fn sha256(path: &Path) -> io::Result<String> {
    let mut input = File::open(path)?;
    let initial = input.metadata()?;
    if !initial.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    let mut length = 0u64;
    loop {
        let count = input.read(&mut buf)?;
        if count == 0 {
            break;
        }
        hasher.update(&buf[..count]);
        length += count as u64;
        if length > initial.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "file changed while hashing",
            ));
        }
    }
    let after = input.metadata()?;
    let current = fs::metadata(path)?;
    if length != initial.len()
        || length != after.len()
        || length != current.len()
        || initial.modified().ok() != after.modified().ok()
        || after.modified().ok() != current.modified().ok()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file changed while hashing",
        ));
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(crate) fn is_redirect(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

fn verify_entry(path: &Path, directory: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if is_redirect(&meta)
                || if directory {
                    !meta.is_dir()
                } else {
                    !meta.is_file()
                } =>
        {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsafe file target",
            ))
        }
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Verify every existing component, including the root, before a journal
/// operation. Callers pass the relative path computed from their selected root.
pub fn checked_child(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path");
    if !root.is_absolute() || relative.is_empty() || relative.contains([':', '\0']) {
        return Err(invalid());
    }
    let mut path = root.to_owned();
    verify_entry(root, true)?;
    let mut parts = relative.split(['/', '\\']).peekable();
    while let Some(part) = parts.next() {
        if matches!(part, "" | "." | "..") || part.ends_with([' ', '.']) {
            return Err(invalid());
        }
        #[cfg(windows)]
        {
            let stem = part
                .split('.')
                .next()
                .unwrap_or("")
                .trim_end()
                .to_ascii_uppercase();
            if matches!(
                stem.as_str(),
                "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
            ) || matches!(
                stem.strip_prefix("COM")
                    .or_else(|| stem.strip_prefix("LPT")),
                Some("0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            ) {
                return Err(invalid());
            }
        }
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) if is_redirect(&meta) || (parts.peek().is_some() && !meta.is_dir()) => {
                return Err(invalid());
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => (),
        }
    }
    Ok(path)
}

// Check from the volume root down. Checking only the immediate parent
// would allow mkdir or persist to follow a junction higher up the path.
pub(crate) fn verify_parents(parent: &Path) -> io::Result<()> {
    for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if !dir.as_os_str().is_empty() {
            verify_entry(dir, true)?;
        }
    }
    Ok(())
}

/// The temporary file is created exclusively on the destination volume.
/// Drop removes only our own scratch file, even when publication fails.
pub fn atomic_write(path: &Path, bytes: &[u8], flush: bool) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent directory"))?;
    verify_parents(parent)?;
    if !parent.is_dir() {
        fs::create_dir_all(parent)?;
        verify_parents(parent)?;
    }
    verify_entry(path, false)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    if flush {
        tmp.as_file().sync_all()?;
    }
    let mut attempts = 0;
    loop {
        verify_parents(parent)?;
        verify_entry(path, false)?;
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(e)
                if cfg!(windows)
                    && matches!(e.error.raw_os_error(), Some(5 | 32 | 33))
                    && attempts < 4 =>
            {
                tmp = e.file;
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(40 * attempts));
            }
            Err(e) => return Err(e.error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    pub(super) fn write_game(exe: &Path, bits: u32, marker: &[u8]) {
        // Same non-executable PE fixture as test/fixtures/pe.js. Review
        // performs its own scan and must see the same game executable.
        let mut image = vec![0u8; 131072];
        image[0..2].copy_from_slice(b"MZ");
        image[0x3c] = 0x80;
        image[0x80..0x82].copy_from_slice(b"PE");
        let (machine, size, magic) = if bits == 64 {
            (0x8664u16, 240, 0x20bu16)
        } else {
            (0x14c, 224, 0x10b)
        };
        image[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        image[0x94] = size;
        image[0x96] = 0x22;
        image[0x98..0x9a].copy_from_slice(&magic.to_le_bytes());
        image[0x1000..0x1000 + marker.len()].copy_from_slice(marker);
        fs::write(exe, image).unwrap();
    }

    #[test]
    fn writes_unicode_json_and_replaces_the_name_not_a_linked_original() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("配置 文件.json");
        let backup = root.path().join("original");
        atomic_write(&path, b"abc", true).unwrap();
        fs::hard_link(&path, &backup).unwrap();
        atomic_write(&path, br#"{"v":2}"#, true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), br#"{"v":2}"#);
        assert_eq!(
            sha256(&backup).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }
    #[test]
    fn refuses_bad_targets_without_touching_their_contents() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        for bad in [
            "",
            "../other",
            "x/../other",
            "..\\out",
            "/abs",
            r"C:\test",
            "x:stream",
            "x./f",
        ] {
            assert!(checked_child(root, bad).is_err(), "{bad}");
        }
        assert_eq!(
            checked_child(root, "data/one").unwrap(),
            root.join("data").join("one")
        );
        let target = root.join("folder");
        fs::create_dir(&target).unwrap();
        assert!(atomic_write(&target, b"not valid", false).is_err());
        assert!(target.is_dir());
        assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    }
}
