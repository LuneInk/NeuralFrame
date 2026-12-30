//! Background software is only an observation. Loaded hooks are tied to a
//! specific game process and must never be inferred from the desktop list.
use super::{items, process, text};
use crate::hardware::now;
use serde_json::{Value, json};
use std::sync::Mutex;

fn label(process: &str) -> Option<&'static str> {
    let name = process.trim().to_ascii_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "rtss" => Some("RTSS"),
        "msiafterburner" => Some("MSI Afterburner"),
        "skif" | "skifsvc32" | "skifsvc64" | "specialk" => Some("Special K"),
        "gamepp" | "gamepp64" => Some("GamePP"),
        "discord" | "discordcanary" | "discordptb" => Some("Discord"),
        "nvidia overlay" | "nvidia share" => Some("NVIDIA Overlay"),
        "obs64" | "obs32" => Some("OBS Studio"),
        "overwolf" => Some("Overwolf"),
        "bdcam" => Some("Bandicam"),
        _ => None,
    }
}

fn collect() -> Option<Vec<&'static str>> {
    let mut found = Vec::new();
    process::each_process(|_, name| {
        if let Some(tool) = label(name) {
            found.push((name.to_ascii_lowercase(), tool));
        }
    })
    .ok()?;
    found.sort_unstable();
    let mut unique = Vec::new();
    for (_, tool) in found {
        if !unique.contains(&tool) {
            unique.push(tool);
        }
    }
    Some(unique)
}

pub(super) fn loaded(proc: &Value, now: u64) -> Value {
    let modules = items(&proc["modules"]);
    let mut loaded = vec![];
    let status = if proc["pid"].as_u64().unwrap_or_default() == 0
        || text(&proc["processBirth"]).is_empty() && text(&proc["startedAt"]).is_empty()
    {
        "unknown"
    } else if !text(&proc["moduleError"]).is_empty() || modules.is_empty() {
        "unreadable"
    } else {
        for item in modules {
            let path = item["path"]
                .as_str()
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| text(&item["name"]));
            let module = path
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let name = match module.as_str() {
                "rtsshooks.dll" | "rtsshooks64.dll" => "RTSS",
                "specialk32.dll" | "specialk64.dll" => "Special K",
                "gamepphook.dll" | "gamepphook64.dll" => "GamePP",
                "discordhook.dll" | "discordhook64.dll" => "Discord",
                "nvspcap.dll" | "nvspcap64.dll" => "NVIDIA Overlay",
                "graphics-hook32.dll" | "graphics-hook64.dll" => "OBS Studio",
                "owclient.dll" | "owclient64.dll" => "Overwolf",
                "bdcam.dll" | "bdcam64.dll" => "Bandicam",
                "gameoverlayrenderer.dll" | "gameoverlayrenderer64.dll" => "Steam Overlay",
                _ => continue,
            };
            if !loaded.contains(&name) {
                loaded.push(name);
            }
        }
        "ok"
    };
    json!({"status":status,"checkedAt":now,"loaded":loaded,"background":[]})
}

pub fn check() -> Value {
    static CACHE: Mutex<Option<(u64, Value)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((stamp, snapshot)) = &*cache
        && now().checked_sub(*stamp).is_some_and(|age| age < 5000)
    {
        return snapshot.clone();
    }
    let background = collect();
    let stamp = now();
    let status = if background.is_some() {
        "ok"
    } else {
        "unreadable"
    };
    let snapshot = json!({
        "status":status, "checkedAt":stamp, "loaded":[], "background":background.unwrap_or_default()
    });
    if status == "ok" {
        *cache = Some((stamp, snapshot.clone()));
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_process_mapping_never_returns_paths_or_loaded_hooks() {
        assert_eq!(label("RTSS.EXE"), Some("RTSS"));
        assert_eq!(label("DiscordPTB"), Some("Discord"));
        assert_eq!(label("NVIDIA Share.exe"), Some("NVIDIA Overlay"));
        assert_eq!(label("SKIFsvc64.exe"), Some("Special K"));
        for name in [
            "steam.exe",
            "unrelated.exe",
            "discordhook64.dll",
            r"C:\dir\rtss.exe",
        ] {
            assert_eq!(label(name), None);
        }
        let snapshot = check();
        assert_eq!(snapshot["loaded"], json!([]));
        if snapshot["status"] == "ok" {
            assert_eq!(check(), snapshot);
        } else {
            assert_eq!(snapshot["status"], "unreadable");
        }
    }
}
