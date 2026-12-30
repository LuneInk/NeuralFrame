//! Hardware requests for the main desktop window.
use serde_json::{Value, json};
#[cfg(windows)]
mod preflight;
#[cfg(windows)]
pub(crate) use preflight::{attach, bind_targets, review};
#[cfg(windows)]
pub(crate) use snapshots::cached_hardware;
#[cfg(windows)]
mod snapshots;

#[cfg(windows)]
pub fn monitor_info(name: &str) -> Option<f64> {
    use windows_sys::Win32::Graphics::Gdi::{
        DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
    };
    if name.is_empty() || name.contains('\0') {
        return None;
    }
    let name: Vec<_> = name.encode_utf16().chain([0]).collect();
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: the device name is NUL-terminated and the entire DEVMODEW is writable.
    let ok = unsafe { EnumDisplaySettingsW(name.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) };
    // Zero and one mean "use the display's default" rather than a measured rate.
    (ok != 0 && mode.dmDisplayFrequency > 1).then_some(f64::from(mode.dmDisplayFrequency))
}

#[cfg(not(windows))]
pub fn monitor_info(_: &str) -> Option<f64> {
    None
}

fn settings_uri(target: &str) -> Option<&'static str> {
    static SUPPORT: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../src/shared/runtime-support.json"))
            .expect("official support links")
    });
    match target {
        "scheduling" if cfg!(windows) => Some("ms-settings:display-advancedgraphics-default"),
        "perApp" if cfg!(windows) => Some("ms-settings:display-advancedgraphics"),
        key if cfg!(windows) || key == "vcRuntime" => SUPPORT.get(key)?.as_str(),
        _ => None,
    }
}

fn open_settings(target: &str) -> Value {
    let Some(uri) = settings_uri(target) else {
        return json!({"ok": false, "message": "当前系统不支持此设置入口。"});
    };
    if open::that_detached(uri).is_ok() {
        return json!({"ok": true});
    }
    let message = if target == "vcRuntime" {
        "请在 Microsoft Learn 查看 Visual C++ 可再发行程序包。"
    } else if uri.starts_with("https://") {
        return json!({"ok":false});
    } else {
        "请在 Windows 设置 → 系统 → 显示 → 图形中查看。"
    };
    json!({"ok": false, "message": message})
}

pub fn supports(channel: &str) -> bool {
    channel == "open-graphics-settings"
        || cfg!(windows)
            && matches!(
                channel,
                "check-background-overlays"
                    | "get-environment"
                    | "enhanced-hardware"
                    | "game-preflight"
            )
}

pub fn desktop(
    _app: &tauri::AppHandle,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    #[cfg(windows)]
    if channel == "game-preflight" {
        return Some(preflight::request(_app, args));
    }
    #[cfg(windows)]
    if matches!(channel, "get-environment" | "enhanced-hardware") {
        return Some(snapshots::request(_app, channel, args));
    }
    handle(channel, args)
}

pub fn handle(channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    match channel {
        #[cfg(windows)]
        "check-background-overlays" => Some(Ok(
            neuralframe_engine::hardware::runtime::background_overlays(),
        )),
        "open-graphics-settings" => Some(Ok(open_settings(
            args.first().and_then(Value::as_str).unwrap_or_default(),
        ))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fixed_settings_are_available() {
        for target in [
            "",
            "file:///test",
            "ms-settings:other",
            "https://example.com",
        ] {
            let response = handle("open-graphics-settings", &[json!(target)])
                .unwrap()
                .unwrap();
            assert_eq!(
                response,
                json!({"ok":false,"message":"当前系统不支持此设置入口。"})
            );
        }
        assert!(
            settings_uri("vcRuntime")
                .unwrap()
                .starts_with("https://learn.microsoft.com/")
        );
        assert_eq!(settings_uri("perApp").is_some(), cfg!(windows));
        #[cfg(windows)]
        {
            for (key, arch) in [("vcX86", "x86"), ("vcX64", "x64")] {
                assert_eq!(
                    settings_uri(key).unwrap(),
                    format!("https://aka.ms/vc14/vc_redist.{arch}.exe")
                );
            }
            for key in ["wmiHelp", "driverHelp", "nvidiaDriver"] {
                assert!(settings_uri(key).unwrap().starts_with("https://"));
            }
            assert!(settings_uri("vcX64/../../example.exe").is_none());
        }
        assert!(monitor_info("").is_none());
        assert!(monitor_info("a\0b").is_none());
    }
}
