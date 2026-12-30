//! Physical file replacement for game-local edits. Keep copy-on-write previews
//! outside this layer. Hard links share contents and the read-only attribute,
//! so changes to a linked destination must affect its directory entry only.
use super::{is_redirect, verify_entry, verify_parents};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    thread,
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CopyFileW, FILE_FLAG_OPEN_REPARSE_POINT,
    GetFileInformationByHandle, MOVEFILE_REPLACE_EXISTING, MoveFileExW,
};

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "unsafe file target")
}

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    // Node callers supply resolved, absolute paths. Keep long drive and UNC
    // paths working even on systems without the global long-path setting.
    if !path.is_absolute() {
        return Err(invalid());
    }
    let mut chars: Vec<u16> = path.as_os_str().encode_wide().collect();
    if chars.contains(&0) {
        return Err(invalid());
    }
    for ch in &mut chars {
        if *ch == b'/' as u16 {
            *ch = b'\\' as u16;
        }
    }
    if chars.len() >= 248 && !chars.starts_with(&[92, 92, 63, 92]) {
        if chars.starts_with(&[92, 92]) {
            chars.splice(..2, r"\\?\UNC\".encode_utf16());
        } else {
            chars.splice(..0, r"\\?\".encode_utf16());
        }
    }
    chars.push(0);
    Ok(chars)
}

fn parent(path: &Path) -> io::Result<&Path> {
    let dir = path
        .parent()
        .filter(|p| p.is_absolute())
        .ok_or_else(invalid)?;
    verify_parents(dir)?;
    Ok(dir)
}

pub(crate) fn linked(path: &Path) -> io::Result<bool> {
    // Request metadata only. An unrelated handle may deny read/write sharing.
    let file = match File::options()
        .access_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    let meta = file.metadata()?;
    if is_redirect(&meta) || !meta.is_file() {
        return Err(invalid());
    }
    Ok(file_info(&file)?.nNumberOfLinks > 1)
}

pub(crate) fn file_info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle for this call, and info is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

// This module is Windows-only. Only FILE_ATTRIBUTE_READONLY is changed,
// unlike Unix, where set_readonly(false) can also grant access to others.
#[allow(clippy::permissions_set_readonly_false)]
fn clear_read_only(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if is_redirect(&meta) || !meta.is_file() {
        return Err(invalid());
    }
    let mut permission = meta.permissions();
    if permission.readonly() {
        permission.set_readonly(false);
        fs::set_permissions(path, permission)?;
    }
    Ok(())
}

pub fn make_writable(path: &Path) -> io::Result<bool> {
    parent(path)?;
    if linked(path)? {
        return Ok(false);
    }
    clear_read_only(path)?;
    Ok(true)
}

fn rename(source: &Path, destination: &Path) -> io::Result<()> {
    let source = wide(source)?;
    let destination = wide(destination)?;
    // SAFETY: both path buffers are NUL-terminated and live through the call.
    if unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A background antivirus scan can hold a freshly materialized package open.
/// Retry only sharing/access failures. The caller owns failed staging files.
pub fn publish_file(source: &Path, destination: &Path) -> io::Result<()> {
    let mut attempts = 0;
    loop {
        parent(source)?;
        parent(destination)?;
        verify_entry(source, false)?;
        verify_entry(destination, false)?;
        match rename(source, destination) {
            Err(e) if attempts < 4 && matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                attempts += 1;
                thread::sleep(Duration::from_millis(40 * attempts));
            }
            result => return result,
        }
    }
}

fn copy(source: &Path, destination: &Path, exclusive: bool) -> io::Result<()> {
    let source = wide(source)?;
    let destination = wide(destination)?;
    // SAFETY: both buffers are NUL-terminated and borrowed only for this call.
    if unsafe { CopyFileW(source.as_ptr(), destination.as_ptr(), exclusive.into()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn copy_exclusive(source: &Path, destination: &Path) -> io::Result<()> {
    parent(destination)?;
    copy(source, destination, true)
}

/// Retain the partial file on I/O failure so the owning journal can reverse
/// the write. AlreadyExists means no part of this operation ran.
pub fn write_exclusive(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    parent(destination)?;
    File::create_new(destination)?.write_all(bytes)
}

fn replace(
    destination: &Path,
    materialize: impl Fn(&Path, bool) -> io::Result<()>,
) -> io::Result<()> {
    let dir = parent(destination)?;
    verify_entry(destination, false)?;
    if !linked(destination)? {
        return materialize(destination, false);
    }
    // Only own a name after exclusive creation. tempfile::persist would
    // reset Windows attributes on copied snapshots. Rename them unmodified.
    let mut temp = tempfile::Builder::new()
        .prefix(".neuralframe-")
        .suffix(".tmp")
        .rand_bytes(16)
        .make_in(dir, |scratch| materialize(scratch, true))?;
    if let Err(e) = rename(temp.path(), destination) {
        let _ = make_writable(temp.path());
        return Err(e);
    }
    temp.disable_cleanup(true);
    Ok(())
}

pub fn copy_file(
    source: &Path,
    destination: &Path,
    writable: bool,
    clear_readonly: bool,
) -> io::Result<()> {
    replace(destination, |path, exclusive| {
        if clear_readonly && !exclusive {
            let _ = clear_read_only(path);
        }
        copy(source, path, exclusive)?;
        if writable {
            let _ = clear_read_only(path);
        }
        Ok(())
    })
}

/// Preserve the caller's bytes verbatim, including UTF-16, BOMs and NULs.
pub fn write_bytes(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    replace(destination, |path, exclusive| {
        if !exclusive {
            let _ = clear_read_only(path);
            return fs::write(path, bytes);
        }
        let mut file = File::create_new(path)?;
        let outcome = file.write_all(bytes);
        drop(file);
        if outcome.is_err() {
            let _ = fs::remove_file(path);
        }
        outcome
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_replacements_keep_neighbor_content_and_attributes() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("原件.dll");
        let outside = root.path().join("neighbor");
        let target = root.path().join("config.ini");
        fs::write(&source, b"new").unwrap();
        fs::write(&outside, b"original").unwrap();
        fs::hard_link(&outside, &target).unwrap();
        assert!(!make_writable(&target).unwrap());
        write_bytes(&target, b"\xff\xfe\0\0").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"\xff\xfe\0\0");
        assert_eq!(fs::read(&outside).unwrap(), b"original");
        fs::remove_file(&target).unwrap();
        fs::hard_link(&outside, &target).unwrap();
        let mut permissions = fs::metadata(&source).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&source, permissions).unwrap();
        copy_file(&source, &target, false, true).unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"original");
        assert!(fs::metadata(&target).unwrap().permissions().readonly());
        copy_file(&source, &target, true, true).unwrap();
        assert!(!fs::metadata(&target).unwrap().permissions().readonly());
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 3);
        make_writable(&source).unwrap();
    }

    #[test]
    fn exclusive_snapshot_never_claims_an_existing_name() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("source");
        let b = root.path().join("snapshot");
        fs::write(&a, b"first").unwrap();
        copy_exclusive(&a, &b).unwrap();
        fs::write(&a, b"second").unwrap();
        assert_eq!(
            copy_exclusive(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&b).unwrap(), b"first");
    }
}
