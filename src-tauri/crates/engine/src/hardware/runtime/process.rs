//! Read only process identities requested by the game scan. An inaccessible
//! process with the same basename is kept as ambiguity, never guessed.
use super::*;
use std::{
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_BAD_LENGTH, ERROR_NO_MORE_FILES, FILETIME, GetLastError, INVALID_HANDLE_VALUE,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW,
            PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPMODULE,
            TH32CS_SNAPMODULE32, TH32CS_SNAPPROCESS,
        },
        Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};

fn wide(buffer: &[u16]) -> String {
    String::from_utf16_lossy(&buffer[..buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len())])
}
fn snapshot(flags: u32, pid: u32) -> io::Result<OwnedHandle> {
    for retry in 0..3 {
        // SAFETY: CreateToolhelp32Snapshot returns either INVALID_HANDLE_VALUE
        // or a newly owned snapshot. Retry only a transient loader-list race.
        unsafe {
            let handle = CreateToolhelp32Snapshot(flags, pid);
            if handle != INVALID_HANDLE_VALUE {
                return Ok(OwnedHandle::from_raw_handle(handle));
            }
            if GetLastError() != ERROR_BAD_LENGTH || retry == 2 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    unreachable!()
}
pub(super) fn each_process(mut visit: impl FnMut(u32, &str)) -> io::Result<()> {
    let handle = snapshot(TH32CS_SNAPPROCESS, 0)?;
    let mut row = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: The snapshot and sized row outlive all Process32 calls.
    unsafe {
        let mut ok = Process32FirstW(handle.as_raw_handle(), &mut row);
        while ok != 0 {
            visit(row.th32ProcessID, &wide(&row.szExeFile));
            ok = Process32NextW(handle.as_raw_handle(), &mut row);
        }
        if GetLastError() != ERROR_NO_MORE_FILES {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
fn modules(pid: u32) -> io::Result<Vec<Value>> {
    let handle = snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid)?;
    let mut row = MODULEENTRY32W {
        dwSize: size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    let mut loaded = Vec::new();
    // SAFETY: Module32* fills only the local sized entry. No remote process
    // memory is read and module handles in the snapshot are never opened.
    unsafe {
        let mut ok = Module32FirstW(handle.as_raw_handle(), &mut row);
        while ok != 0 {
            loaded.push(json!({"name":wide(&row.szModule),"path":wide(&row.szExePath)}));
            ok = Module32NextW(handle.as_raw_handle(), &mut row);
        }
        if GetLastError() != ERROR_NO_MORE_FILES {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(loaded)
}
fn ticks(value: FILETIME) -> u64 {
    (value.dwHighDateTime as u64) << 32 | value.dwLowDateTime as u64
}
fn birth(handle: &OwnedHandle) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [start, exit, kernel, user] = &mut times;
    // SAFETY: The open query handle and four independent FILETIMEs are valid
    // for the duration of the call.
    if unsafe { GetProcessTimes(handle.as_raw_handle(), start, exit, kernel, user) } == 0
        || ticks(*exit) != 0
    {
        return None;
    }
    Some(ticks(*start))
}
fn identity(pid: u32) -> Option<(OwnedHandle, String, u64)> {
    // SAFETY: OpenProcess requests identity access only. The UTF-16 buffer
    // length is passed in code units. OwnedHandle closes on all exit paths.
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if raw.is_null() {
            return None;
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        let mut image = vec![0u16; 32768];
        let mut len = image.len() as u32;
        if QueryFullProcessImageNameW(raw, 0, image.as_mut_ptr(), &mut len) == 0 {
            return None;
        }
        let started = birth(&handle)?;
        Some((
            handle,
            String::from_utf16_lossy(&image[..len as usize]),
            started,
        ))
    }
}
fn started(ticks: u64) -> Option<String> {
    let unix = ticks as i128 - 116_444_736_000_000_000;
    let date = chrono::DateTime::from_timestamp(
        unix.div_euclid(10_000_000) as i64,
        (unix.rem_euclid(10_000_000) * 100) as u32,
    )?;
    Some(format!(
        "{}.{:07}Z",
        date.format("%Y-%m-%dT%H:%M:%S"),
        date.timestamp_subsec_nanos() / 100
    ))
}
pub(super) fn query(exes: &[PathBuf]) -> Result<Value> {
    let names = exes
        .iter()
        .map(|p| basename(p).to_lowercase())
        .collect::<HashSet<_>>();
    let paths = exes.iter().map(|p| key(p)).collect::<HashSet<_>>();
    let mut processes = vec![];
    let mut unreadable = vec![];
    each_process(|pid, name| {
        if !names.contains(&name.to_lowercase()) {
            return;
        }
        let Some((handle, exe, stamp)) = identity(pid) else {
            unreadable.push(json!({"pid":pid,"name":name}));
            return;
        };
        if !paths.contains(&key(Path::new(&exe))) {
            return;
        }
        let Some(start) = started(stamp) else {
            return;
        };
        let (modules, error) = match modules(pid) {
            Ok(items) if items.is_empty() => (items, json!("access_denied")),
            Ok(items) => (items, Value::Null),
            Err(_) => (vec![], json!("access_denied_or_exited")),
        };
        if birth(&handle) != Some(stamp)
            || modules
                .first()
                .is_some_and(|m| key(Path::new(text(&m["path"]))) != key(Path::new(&exe)))
        {
            return;
        }
        processes.push(json!({"pid":pid,"exe":exe,"startedAt":start,"processBirth":stamp.to_string(),"modules":modules,"moduleError":error}));
    })?;
    Ok(json!({"processes":processes,"unreadable":unreadable}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn own_identity_matches_the_process_and_its_first_module() -> Result<()> {
        let exe = std::env::current_exe()?;
        let answer = query(std::slice::from_ref(&exe))?;
        let current = items(&answer["processes"])
            .iter()
            .find(|v| v["pid"] == std::process::id())
            .unwrap();
        assert!(current["moduleError"].is_null());
        assert_eq!(
            key(Path::new(text(&current["modules"][0]["path"]))),
            key(&exe)
        );
        assert!(milliseconds(&current["startedAt"]).is_some());
        assert!(text(&current["processBirth"]).parse::<u64>().is_ok());
        assert!(items(&query(&[exe.with_file_name("unrelated.exe")])?["processes"]).is_empty());
        Ok(())
    }
}
