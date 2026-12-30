//! Inspect local process paths without depending on WMI or a PowerShell
//! subprocess. Fall back to probing mapped images if process enumeration fails.
use super::*;
use crate::storage::{
    journal::{JournalError, key, previous_executable},
    restore::has_pending_recovery,
};
use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        io::{FromRawHandle, OwnedHandle},
    },
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
};
const HELPER: &str = "dlss5-feed-host64.exe";

struct Process {
    id: u32,
    name: String,
    path: Option<PathBuf>,
}
fn image_path(id: u32) -> Option<PathBuf> {
    // SAFETY: QueryFullProcessImageNameW receives the writable buffer's length
    // in wide characters. OwnedHandle closes the process handle on all exits.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if process.is_null() {
            return None;
        }
        let _process = OwnedHandle::from_raw_handle(process);
        let mut buffer = vec![0u16; 32768];
        let mut size = buffer.len() as u32;
        if QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut size) == 0 {
            return None;
        }
        Some(PathBuf::from(OsString::from_wide(&buffer[..size as usize])))
    }
}
fn processes() -> io::Result<Vec<Process>> {
    // SAFETY: We own the snapshot for every enumeration call. dwSize is set
    // before the first call and strings are bounded by the struct's array.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let _snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut item = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut result = Vec::new();
        let mut ok = Process32FirstW(snapshot, &mut item);
        while ok != 0 {
            let name = &item.szExeFile;
            let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
            result.push(Process {
                id: item.th32ProcessID,
                name: String::from_utf16_lossy(&name[..len]),
                path: image_path(item.th32ProcessID),
            });
            ok = Process32NextW(snapshot, &mut item);
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
            return Err(err);
        }
        Ok(result)
    }
}
fn helpers(root: &Path, exe: Option<&Path>) -> [PathBuf; 2] {
    let dir = exe.and_then(Path::parent).unwrap_or(root);
    [dir.join("host64").join(HELPER), dir.join(HELPER)]
}
fn probe(file: &Path) -> Option<i32> {
    File::options()
        .read(true)
        .write(true)
        .open(file)
        .err()
        .and_then(|e| e.raw_os_error())
}
fn matches_process(process: &Process, root: &Path, exe: Option<&Path>) -> bool {
    if process.id == std::process::id() {
        return false;
    }
    if let Some(file) = &process.path {
        return key(file).starts_with(&format!("{}\\", key(root).trim_end_matches('\\')));
    }
    if exe
        .and_then(Path::file_name)
        .is_some_and(|s| s.to_string_lossy().to_lowercase() == process.name.to_lowercase())
    {
        return true;
    }
    process.name.eq_ignore_ascii_case(HELPER)
        && helpers(root, exe)
            .iter()
            .any(|path| matches!(probe(path), Some(32 | 33)))
}

pub fn game_images_in_use(root: &Path, exe: Option<&Path>) -> bool {
    let helper = helpers(root, exe);
    let mut denied = Vec::new();
    for path in exe.into_iter().chain(helper.iter().map(PathBuf::as_path)) {
        match probe(path) {
            Some(32 | 33) => return true,
            Some(5) => denied.push(path),
            _ => (),
        }
    }
    if denied.is_empty() {
        return false;
    }
    // A read-only image alone is not evidence that it is running. Only
    // match its basename when Windows will not disclose the process path.
    processes()
        .map(|rows| {
            rows.iter().any(|process| {
                denied.iter().any(|file| {
                    if let Some(path) = &process.path {
                        key(path) == key(file)
                    } else {
                        file.file_name().is_some_and(|s| {
                            s.to_string_lossy().to_lowercase() == process.name.to_lowercase()
                        })
                    }
                })
            })
        })
        .unwrap_or(true)
}

pub fn assert_game_closed(root: &Path, exe: Option<&Path>) -> anyhow::Result<()> {
    let matches = match processes() {
        Ok(rows) => rows
            .into_iter()
            .filter(|p| matches_process(p, root, exe))
            .map(|p| p.name)
            .collect::<Vec<_>>(),
        Err(_) => {
            let prev;
            let exe = if exe.is_none() && has_pending_recovery(root) {
                prev = previous_executable(root)?.ok_or_else(|| {
                    JournalError::Rejected(
                        "errRecoveryProcess",
                        "暂时无法确认游戏是否已关闭。请关闭游戏，再重试恢复。".into(),
                    )
                })?;
                Some(prev.as_path())
            } else {
                exe
            };
            if !game_images_in_use(root, exe) {
                return Ok(());
            }
            vec!["an executable is in use.".to_owned()]
        }
    };
    if !matches.is_empty() {
        return Err(JournalError::Rejected(
            "errGameRunning",
            format!("Close the game and helper first: {}", matches.join(", ")),
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn process_matching_observes_directory_boundaries_and_omitted_paths() {
        let root = Path::new(r"C:\Games\Title");
        let exe = root.join("Game.exe");
        let mut row = Process {
            id: u32::MAX,
            name: "Game.exe".into(),
            path: Some(PathBuf::from(r"C:\Games\Title+Extra\Game.exe")),
        };
        assert!(!matches_process(&row, root, Some(&exe)));
        row.path = Some(PathBuf::from(r"C:\games\Title\bin\other.exe"));
        assert!(matches_process(&row, root, None));
        row.path = None;
        assert!(matches_process(&row, root, Some(&exe)));
        row.name = HELPER.into();
        assert!(!matches_process(&row, root, Some(&exe)));
    }
    #[test]
    fn enumerates_process_image_of_current_test_without_opening_for_write() {
        let list = processes().unwrap();
        let this = list.iter().find(|r| r.id == std::process::id()).unwrap();
        assert_eq!(
            key(this.path.as_ref().unwrap()),
            key(&std::env::current_exe().unwrap())
        );
    }
}
