//! Native commands only. A rejected operation must never be replayed by another host.
use crate::{desktop, hardware, platform};
use serde_json::{Value, json};
use std::{fs, path::Path};
use tauri::{AppHandle, Manager};

pub fn supports(channel: &str) -> bool {
    (cfg!(windows)
        && matches!(
            channel,
            "overlay-bridge" | "overlay-preferences" | "overlay-save-preferences"
        ))
        || hardware::supports(channel)
        || matches!(channel, "copy-text" | "set-tray-labels" | "open")
}

pub fn handle(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value, String> {
    let first = args.first().unwrap_or(&Value::Null);
    if let Some(response) = hardware::desktop(app, channel, args) {
        return response;
    }
    match channel {
        #[cfg(windows)]
        "overlay-bridge" => {
            // Both services register their state before the main window opens.
            let backend = app.state::<crate::backend::Backend>();
            Ok(app
                .state::<crate::overlay::Overlay>()
                .status(&backend.resources))
        }
        #[cfg(windows)]
        "overlay-preferences" | "overlay-save-preferences" => {
            Ok(app.state::<crate::overlay::Overlay>().preferences(
                app,
                (channel == "overlay-save-preferences").then_some(first),
            ))
        }
        "copy-text" => {
            let valid = first
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 16 * 1024 * 1024);
            Ok(json!(
                valid && platform::request(app, "clipboard", first.clone()).is_ok()
            ))
        }
        "set-tray-labels" => {
            if let Ok(labels) = serde_json::from_value(first.clone()) {
                desktop::labels(app, labels);
            }
            Ok(json!(true))
        }
        "open" => {
            let dir = Path::new(first.as_str().unwrap_or_default());
            if !dir.is_absolute() {
                return Ok(json!("Invalid directory path"));
            }
            let posters = desktop::profile_dir(app).join("posters");
            if dir.as_os_str().eq_ignore_ascii_case(posters.as_os_str()) {
                fs::create_dir_all(&posters).map_err(|e| e.to_string())?;
            }
            match dir.metadata() {
                Err(err) => Ok(json!(err.to_string())),
                Ok(meta) if !meta.is_dir() => Ok(json!("Path is not a directory")),
                Ok(_) => Ok(json!(
                    platform::request(app, "open", first.clone())
                        .err()
                        .map(|e| e.to_string())
                        .unwrap_or_default()
                )),
            }
        }
        _ => Err("未知的桌面操作".into()),
    }
}
