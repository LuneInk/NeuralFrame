//! Windows 10 WebView2 Fixed Version 120+ needs inheritable read and execute
//! permissions for both application package groups. Use the folder's actual
//! DACL so moving a ZIP or restoring a backup never leaves a stale marker.
//! https://learn.microsoft.com/microsoft-edge/webview2/concepts/distribution
use anyhow::{Result, ensure};
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
    ptr::null_mut,
};
use windows_sys::{
    Win32::{
        Foundation::LocalFree,
        Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
            Authorization::{
                BuildTrusteeWithSidW, ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS,
                GetSecurityInfo, SE_FILE_OBJECT, SetEntriesInAclW, SetSecurityInfo,
            },
            DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetLengthSid, INHERIT_ONLY_ACE,
            NO_PROPAGATE_INHERIT_ACE, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        },
        Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
            FILE_SHARE_WRITE, READ_CONTROL, WRITE_DAC,
        },
        System::SystemServices::ACCESS_ALLOWED_ACE_TYPE,
    },
    core::{PCWSTR, w},
};

const RX: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
const INHERIT: u32 = SUB_CONTAINERS_AND_OBJECTS_INHERIT;

struct Local<T>(*mut T);
impl<T> Drop for Local<T> {
    fn drop(&mut self) {
        // SAFETY: only the owning allocation returned by a Win32 LocalAlloc API.
        unsafe { LocalFree(self.0.cast()) };
    }
}

fn check(status: u32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

fn sid(name: PCWSTR) -> io::Result<Local<c_void>> {
    let mut raw = null_mut();
    // SAFETY: both callers supply static, nul-terminated SID strings.
    if unsafe { ConvertStringSidToSidW(name, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Local(raw))
}

fn open_directory(path: &Path, extra: u32) -> Result<File> {
    let handle = OpenOptions::new()
        .read(true)
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES | extra)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)?;
    let meta = handle.metadata()?;
    ensure!(
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Unexpected WebView2 directory"
    );
    Ok(handle)
}

struct Permissions {
    // The ACL points into the security descriptor owned by this struct.
    _descriptor: Local<c_void>,
    acl: *mut ACL,
}

impl Permissions {
    fn read(handle: &File) -> io::Result<Self> {
        let (mut acl, mut descriptor) = (null_mut(), null_mut());
        // SAFETY: handle is live and all requested outputs have writable storage.
        check(unsafe {
            GetSecurityInfo(
                handle.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        })?;
        Ok(Self {
            _descriptor: Local(descriptor),
            acl,
        })
    }

    fn allows(&self, groups: &[Local<c_void>; 2], inheritance: u32) -> io::Result<bool> {
        // A null DACL allows all access. Replacing it would restrict existing users.
        if self.acl.is_null() {
            return Ok(true);
        }
        // GetAce includes inherited grants, e.g. when the ZIP is re-extracted.
        let mut found = [false; 2];
        // SAFETY: the DACL supplied by GetSecurityInfo lives in our descriptor.
        let count = unsafe { (*self.acl).AceCount };
        for index in 0..count {
            let mut raw = null_mut();
            // SAFETY: index is in bounds and the descriptor outlives each ACE.
            if unsafe { GetAce(self.acl, index.into(), &mut raw) } == 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: all ACEs have this header. Only inspect standard allow entries.
            let header = unsafe { &*raw.cast::<ACE_HEADER>() };
            let flags = u32::from(header.AceFlags);
            let size = usize::from(header.AceSize);
            if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE
                || size < size_of::<ACCESS_ALLOWED_ACE>()
                || flags & (INHERIT_ONLY_ACE | NO_PROPAGATE_INHERIT_ACE) != 0
                || flags & inheritance != inheritance
            {
                continue;
            }
            // SAFETY: type and minimum size checked above. SIDs are variable length.
            if unsafe { (*raw.cast::<ACCESS_ALLOWED_ACE>()).Mask } & RX != RX {
                continue;
            }
            let offset = std::mem::offset_of!(ACCESS_ALLOWED_ACE, SidStart);
            for (matched, group) in found.iter_mut().zip(groups) {
                // SAFETY: both groups are valid SIDs. Check the entry can hold a
                // SID of this length before comparing with the system-provided SID.
                *matched |= unsafe {
                    size >= offset + GetLengthSid(group.0) as usize
                        && EqualSid(raw.byte_add(offset), group.0) != 0
                };
            }
        }
        Ok(found == [true; 2])
    }
}

fn groups() -> io::Result<[Local<c_void>; 2]> {
    Ok([sid(w!("S-1-15-2-1"))?, sid(w!("S-1-15-2-2"))?])
}

pub(super) fn ensure_browser_access(path: &Path) -> Result<bool> {
    let groups = groups()?;
    let read = open_directory(path, 0)?;
    if Permissions::read(&read)?.allows(&groups, INHERIT)? {
        return Ok(false);
    }
    // Windows also needs list/traverse rights on the handle to propagate to
    // files that were already unpacked when the folder DACL was written.
    let handle = open_directory(path, WRITE_DAC | RX)?;
    let current = Permissions::read(&handle)?;
    if current.allows(&groups, INHERIT)? {
        return Ok(false);
    }
    let entries = groups.each_ref().map(|group| {
        let mut entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: RX,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: INHERIT,
            ..Default::default()
        };
        // SAFETY: groups are kept alive through SetEntriesInAclW.
        unsafe { BuildTrusteeWithSidW(&mut entry.Trustee, group.0) };
        entry
    });
    let mut merged = null_mut();
    // SAFETY: entries and the old descriptor remain live. Only add RX, preserving other rules.
    check(unsafe {
        SetEntriesInAclW(
            entries.len() as u32,
            entries.as_ptr(),
            current.acl,
            &mut merged,
        )
    })?;
    let merged = Local(merged);
    ensure!(!merged.0.is_null(), "Missing WebView2 permissions");
    // SAFETY: only the verified directory's DACL is updated. The merged ACL remains live.
    check(unsafe {
        SetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            merged.0,
            null_mut(),
        )
    })?;
    ensure!(
        Permissions::read(&handle)?.allows(&groups, INHERIT)?,
        "WebView2 permissions were not applied"
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permissions_propagate_only_inside_browser_and_are_idempotent() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let browser = root.join("内置 WebView2");
        std::fs::create_dir_all(browser.join("EBWebView"))?;
        let file = browser.join("EBWebView/browser.dll");
        std::fs::write(&file, b"fixture")?;
        let groups = groups()?;
        let parent = open_directory(root, 0)?;
        let initial = Permissions::read(&parent)?.allows(&groups, INHERIT)?;
        ensure_browser_access(&browser)?;
        assert!(
            Permissions::read(&open_directory(&browser.join("EBWebView"), 0)?)?
                .allows(&groups, INHERIT)?
        );
        assert!(Permissions::read(&File::open(&file)?)?.allows(&groups, 0)?);
        assert!(!ensure_browser_access(&browser)?);
        assert_eq!(
            Permissions::read(&parent)?.allows(&groups, INHERIT)?,
            initial
        );
        assert!(ensure_browser_access(&file).is_err());
        std::fs::write(&file, b"still writable by its owner")?;
        Ok(())
    }
}
