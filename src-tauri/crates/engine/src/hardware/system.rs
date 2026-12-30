//! All probes are read-only. In particular the registry contains only the
//! preferred scheduling mode, not the effective one.
use crate::pe::Pe;
use serde_json::{Value, json};
use std::{
    fs, io,
    mem::size_of,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::{
    Wdk::{
        Graphics::Direct3D::{
            D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMHDC, D3DKMT_QUERYADAPTERINFO,
            D3DKMTCloseAdapter, D3DKMTOpenAdapterFromHdc, D3DKMTQueryAdapterInfo,
            KMTQAITYPE_DRIVERVERSION,
        },
        System::SystemServices::RtlGetVersion,
    },
    Win32::{
        Graphics::Gdi::{GetDC, ReleaseDC},
        System::{
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW},
            Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount},
        },
    },
};
use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};

fn windows_version() -> Option<OSVERSIONINFOW> {
    let mut data = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: the version structure has the size expected by RtlGetVersion.
    (unsafe { RtlGetVersion(&mut data) } == 0).then_some(data)
}

pub(super) fn hardware() -> Value {
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: memory is sized and writable. The processor query takes no pointers.
    let ram = unsafe { GlobalMemoryStatusEx(&mut memory) } != 0;
    let cores = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    let gb = if ram {
        (memory.ullTotalPhys as f64 * 10.0 / 1_073_741_824.0).round() / 10.0
    } else {
        0.0
    };
    let cpu = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
        .and_then(|key| key.get_value::<String, _>("ProcessorNameString"))
        .unwrap_or_else(|_| "Unknown CPU".to_owned());
    let os = windows_version()
        .map(|v| {
            format!(
                "Windows_NT {}.{}.{} (x64)",
                v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber
            )
        })
        .unwrap_or_else(|| "Windows_NT (x64)".to_owned());
    json!({"os":os,"cpu":cpu.trim(),"cpuCores":cores,"ramGB":gb,"display":null})
}

pub(super) fn registry() -> (Option<u32>, Option<u32>, Option<u32>) {
    let hive = RegKey::predef(HKEY_LOCAL_MACHINE);
    let version = hive
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        .ok();
    let build = version
        .as_ref()
        .and_then(|key| key.get_value::<String, _>("CurrentBuildNumber").ok())
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&n| n > 0)
        .or_else(|| windows_version().map(|v| v.dwBuildNumber));
    let ubr = version.and_then(|key| key.get_value("UBR").ok());
    let mode = hive
        .open_subkey(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers")
        .ok()
        .and_then(|key| key.get_value("HwSchMode").ok());
    (build, ubr, mode)
}

pub(super) fn desktop_driver_model() -> Option<u32> {
    // SAFETY: open the desktop's own adapter. The device context and adapter
    // are released in this call, including failed queries. The driver's model
    // enum is a 32-bit integer; do not infer it from a package version.
    unsafe {
        let dc = GetDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let mut adapter = D3DKMT_OPENADAPTERFROMHDC {
            hDc: dc,
            ..Default::default()
        };
        let opened = D3DKMTOpenAdapterFromHdc(&mut adapter);
        let mut model = 0u32;
        let ok = if opened == 0 {
            let mut details = D3DKMT_QUERYADAPTERINFO {
                hAdapter: adapter.hAdapter,
                Type: KMTQAITYPE_DRIVERVERSION,
                pPrivateDriverData: std::ptr::addr_of_mut!(model).cast(),
                PrivateDriverDataSize: size_of::<u32>() as u32,
            };
            let result = D3DKMTQueryAdapterInfo(&mut details);
            D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER {
                hAdapter: adapter.hAdapter,
            });
            result == 0
        } else {
            false
        };
        ReleaseDC(null_mut(), dc);
        ok.then_some(model)
    }
}

pub(super) fn wddm(model: u32) -> Option<String> {
    match model {
        1102 | 1105 => Some("1.1".to_owned()),
        1000 | 1200 | 1300 | 2000..=3200 if model.is_multiple_of(100) => {
            Some(format!("{}.{}", model / 1000, model % 1000 / 100))
        }
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct RuntimeReport<'a> {
    pub(super) missing: Vec<&'a str>,
    pub(super) wrong: Vec<&'a str>,
    pub(super) unreadable: Vec<&'a str>,
}

enum Component {
    Ready,
    Absent,
    Wrong,
    Unreadable,
}

fn file_status(path: &Path, bits: u32) -> Component {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => match Pe::open(path) {
            Ok(Some(pe)) if pe.bitness(true, false) == Some(bits) => Component::Ready,
            Ok(_) => Component::Wrong,
            Err(_) => Component::Unreadable,
        },
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Component::Absent
        }
        _ => Component::Unreadable,
    }
}

/// An app-local DLL shadows the system copy even when it is unusable.
/// Treat only a genuinely missing local file as a reason to check Windows.
pub(super) fn inspect_runtime(
    root: Option<&Path>,
    local: Option<&Path>,
    bits: u32,
    atomic_wait: bool,
) -> RuntimeReport<'static> {
    inspect_extra(
        root,
        local,
        bits,
        if atomic_wait {
            &["msvcp140_atomic_wait.dll"]
        } else {
            &[]
        },
    )
}

pub(super) fn inspect_extra<'a>(
    root: Option<&Path>,
    local: Option<&Path>,
    bits: u32,
    extra: &[&'a str],
) -> RuntimeReport<'a> {
    let mut result = RuntimeReport::default();
    let system = root.map(|r| r.join(if bits == 32 { "SysWOW64" } else { "System32" }));
    let mut names = vec!["msvcp140.dll", "vcruntime140.dll"];
    if bits == 64 {
        names.push("vcruntime140_1.dll");
    }
    for &name in extra {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    for name in names {
        let state = local.map_or(Component::Absent, |dir| file_status(&dir.join(name), bits));
        let state = match state {
            Component::Absent => system.as_deref().map_or(Component::Unreadable, |dir| {
                file_status(&dir.join(name), bits)
            }),
            present => present,
        };
        match state {
            Component::Ready => (),
            Component::Absent => result.missing.push(name),
            Component::Wrong => result.wrong.push(name),
            Component::Unreadable => result.unreadable.push(name),
        }
    }
    result
}

fn runtime_status(root: &Path, bits: u32) -> &'static str {
    let components = inspect_runtime(Some(root), None, bits, false);
    if !components.missing.is_empty() || !components.wrong.is_empty() {
        "missing"
    } else if !components.unreadable.is_empty() {
        "unknown"
    } else {
        "available"
    }
}

pub(super) fn runtime() -> Value {
    let Some(root) = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        return json!({"x86":"unknown","x64":"unknown"});
    };
    json!({"x86":runtime_status(&root,32),"x64":runtime_status(&root,64)})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wddm_only_accepts_known_driver_model_values() {
        for (model, version) in [
            (1000, "1.0"),
            (1102, "1.1"),
            (1105, "1.1"),
            (2700, "2.7"),
            (3200, "3.2"),
        ] {
            assert_eq!(wddm(model).as_deref(), Some(version));
        }
        for model in [0, 1100, 1234, 1900, 3250, 32001] {
            assert!(wddm(model).is_none());
        }
    }

    #[test]
    fn missing_runtime_takes_priority_over_an_unreadable_component() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("SysWOW64");
        fs::create_dir_all(dir.join("msvcp140.dll")).unwrap();
        assert_eq!(runtime_status(root.path(), 32), "missing");
        fs::create_dir(dir.join("vcruntime140.dll")).unwrap();
        assert_eq!(runtime_status(root.path(), 32), "unknown");
        assert_eq!(runtime_status(root.path(), 64), "missing");
    }
}
