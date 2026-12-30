//! Library settings and user actions. The caller serializes transactions with
//! scans and deployment so an outstanding scan never publishes a stale profile.
use serde_json::{Value, json};
#[cfg(windows)]
mod migration;
#[cfg(windows)]
pub use migration::{migrated_legacy_dir, migration_warnings, vulkan_directory};
use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

fn text(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.trim().is_empty())
}
pub fn load(file: &Path) -> Result<Value, String> {
    let defaults =
        json!({"folders":[],"excludedRoots":[],"manual":[],"posters":{},"hidden":[],"scans":{}});
    let data = match fs::read(file) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(defaults),
        Err(e) => return Err(e.to_string()),
    };
    let mut state: Value =
        serde_json::from_slice(data.strip_prefix(&[239, 187, 191]).unwrap_or(&data))
            .map_err(|e| e.to_string())?;
    let map = state
        .as_object_mut()
        .ok_or("Invalid library.json: expected a settings object.")?;
    for (key, default) in defaults.as_object().unwrap() {
        if !map.contains_key(key) && matches!(key.as_str(), "posters" | "excludedRoots") {
            continue;
        }
        let v = map.entry(key).or_insert(Value::Null);
        if default.is_array() {
            if let Some(items) = v.as_array_mut() {
                items.retain(text)
            } else {
                *v = json!([])
            }
        } else if !v.is_object() {
            *v = json!({})
        }
    }
    for key in ["art", "apiOverrides", "reshadeProxy", "optiscalerVersion"] {
        if !map.get(key).is_some_and(Value::is_object) {
            map.remove(key);
        }
    }
    for key in [
        "excludedFolders",
        "favorites",
        "addons",
        "recents",
        "addonFiles",
        "presetMoves",
    ] {
        let Some(items) = map.get_mut(key).and_then(Value::as_array_mut) else {
            map.remove(key);
            continue;
        };
        match key {
            "recents" => items.retain(|row| text(&row["dir"])),
            "presetMoves" => items.retain(|r| r["from"].is_string() && r["to"].is_string()),
            "addonFiles" => items.retain_mut(|r| {
                if r.is_string() {
                    *r = json!({"path":r})
                }
                if !text(&r["path"]) {
                    return false;
                }
                for key in ["name", "tag"] {
                    if !r[key].is_string() {
                        r[key] = Value::Null
                    }
                }
                if let Some(notes) = r["notes"].as_array_mut() {
                    notes.retain(Value::is_string)
                } else {
                    r["notes"] = Value::Null
                }
                true
            }),
            _ => items.retain(text),
        }
    }
    Ok(state)
}

#[cfg(windows)]
fn path_key(s: &str) -> String {
    crate::windows_path::key(Path::new(s))
}
#[cfg(not(windows))]
fn path_key(s: &str) -> String {
    let normalized = std::path::absolute(s).unwrap_or_else(|_| s.into());
    let name = normalized
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase();
    name.trim_end_matches('\\').to_owned()
}
fn same(a: &Value, b: &str) -> bool {
    a.as_str().is_some_and(|s| path_key(s) == b)
}
fn entries<'a>(state: &'a mut Value, field: &str) -> &'a mut Vec<Value> {
    if !state[field].is_array() {
        state[field] = json!([])
    }
    state[field].as_array_mut().unwrap()
}
fn remove(state: &mut Value, field: &str, key: &str) {
    entries(state, field).retain(|v| !same(v, key));
}
fn push(state: &mut Value, field: &str, key: &str, v: Value) -> bool {
    let items = entries(state, field);
    if items.iter().any(|r| same(r, key)) {
        return false;
    }
    items.push(v);
    true
}
fn language(s: &str) -> bool {
    let mut parts = s.split(['-', '_']);
    let primary = parts.next().unwrap_or_default();
    (2..=3).contains(&primary.len())
        && primary.bytes().all(|b| b.is_ascii_alphabetic())
        && parts.all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

pub const CHANNELS: &[&str] = &[
    "boot",
    "settings",
    "set-rail",
    "set-skin",
    "set-lang",
    "set-theme",
    "set-close-to-tray",
    "set-remember-window",
    "set-safe-graphics",
    "set-group-games-by-store",
    "set-auto-scan-drives",
    "hide",
    "unhide",
    "add-game-path",
    "exclude-root",
    "remove-folder",
    "restore-scan-root",
    "reset-library",
    "toggle-favorite",
    "acknowledge-preset-moves",
    "touch",
    "acknowledge-driver",
    "add-folder",
    "add-game",
];

/// Read these projections directly from the current profile. They never edit
/// settings and do not need a transaction or copies of the game's scan data.
pub fn boot(state: &Value, context: &Value) -> Value {
    let lang = state["lang"]
        .as_str()
        .unwrap_or_default()
        .split(['-', '_'])
        .next()
        .unwrap_or_default();
    json!({"version":context["version"],"distribution":context["distribution"],"payloadMissing":null,
        "theme":state["theme"].as_str().filter(|s|!s.is_empty()).unwrap_or("light"),
        "skin":if state["skin"]=="two"{"two"}else{"one"},
        "rail":if state["rail"]=="on"{"on"}else{"off"},
        "lang":if lang.eq_ignore_ascii_case("en"){"en"}else{"zh"},
        "safeGraphics":context["safeGraphics"]==true || state["safeGraphics"]==true,
        "maximized":context["maximized"]==true,"groupGamesByStore":state["groupGamesByStore"]!=false})
}

pub fn settings(state: &Value, context: &Value) -> Result<Value, String> {
    let posters = Path::new(context["userData"].as_str().ok_or("Missing profile")?).join("posters");
    let count = fs::read_dir(&posters)
        .map(|rows| rows.count())
        .unwrap_or_default();
    Ok(
        json!({"folders":state["folders"],"stateFile":context["stateFile"],"posterDir":posters,"posterCount":count,"roots":context["roots"],
        "excludedRoots":state.get("excludedRoots").cloned().unwrap_or(json!([])),"hidden":state["hidden"],
        "autoScanDrives":state["autoScanDrives"]==true,"groupGamesByStore":state["groupGamesByStore"]!=false,
        "closeToTray":state["closeToTray"]!=false,"safeGraphics":state["safeGraphics"]==true,
        "rememberWindow":state["rememberWindow"]==true,"skin":if state["skin"]=="two"{"two"}else{"one"}}),
    )
}

/// Produce only changed fields. Unrelated cache objects keep their identity
/// and there is a single write of library.json even for compound operations.
pub fn action(
    channel: &str,
    args: &[Value],
    mut state: Value,
    context: &Value,
) -> Result<Value, String> {
    if !state.is_object() {
        return Err("Invalid profile".into());
    }
    let before = state.clone();
    let first = args.first().unwrap_or(&Value::Null);
    let dir = first.as_str().unwrap_or_default();
    let valid = Path::new(dir).is_absolute();
    let flag = first == true;
    let mut roots = context["roots"].clone();
    let mut persist = true;
    let value = match channel {
        "boot" => {
            persist = false;
            boot(&state, context)
        }
        "settings" => {
            persist = false;
            settings(&state, context)?
        }
        "set-rail" | "set-skin" | "set-theme" | "set-lang" => {
            let name = &channel[4..];
            let v = match name {
                "rail" => {
                    if dir == "on" {
                        "on"
                    } else {
                        "off"
                    }
                }
                "skin" => {
                    if dir == "two" {
                        "two"
                    } else {
                        "one"
                    }
                }
                "theme" => {
                    if dir == "light" {
                        "light"
                    } else {
                        "dark"
                    }
                }
                _ => {
                    if language(dir) {
                        dir
                    } else {
                        "zh"
                    }
                }
            };
            state[name] = json!(v);
            if matches!(name, "rail" | "skin") {
                json!({"ok":true,(name):v})
            } else {
                json!(v)
            }
        }
        "set-close-to-tray"
        | "set-safe-graphics"
        | "set-remember-window"
        | "set-group-games-by-store"
        | "set-auto-scan-drives" => {
            let field = match channel {
                "set-close-to-tray" => "closeToTray",
                "set-safe-graphics" => "safeGraphics",
                "set-remember-window" => "rememberWindow",
                "set-group-games-by-store" => "groupGamesByStore",
                _ => "autoScanDrives",
            };
            state[field] = json!(flag);
            if !flag && field == "rememberWindow" {
                state.as_object_mut().unwrap().remove("windowState");
            }
            if !flag && field == "autoScanDrives" {
                roots = json!([]);
            }
            if field == "safeGraphics" {
                json!({"ok":true,"on":flag,"effective":flag || context["safeGraphics"]==true})
            } else {
                json!(flag)
            }
        }
        "reset-library" => {
            for field in ["folders", "excludedRoots", "manual", "hidden", "recents"] {
                state[field] = json!([])
            }
            for field in ["scans", "posters"] {
                state[field] = json!({})
            }
            state.as_object_mut().unwrap().remove("excludedFolders");
            roots = json!([]);
            json!(true)
        }
        "acknowledge-driver" => {
            persist = false;
            if !dir.is_empty() {
                let names = entries(&mut state, "driverAcknowledged");
                if !names.contains(first) {
                    names.push(first.clone());
                    names.drain(..names.len().saturating_sub(8));
                    persist = true;
                }
            }
            json!(!dir.is_empty())
        }
        "acknowledge-preset-moves" => {
            persist = false;
            if let (Some(dirs), Some(moves)) = (
                first.as_array(),
                state.get_mut("presetMoves").and_then(Value::as_array_mut),
            ) {
                let old = moves.len();
                let keys = dirs
                    .iter()
                    .filter_map(Value::as_str)
                    .map(path_key)
                    .collect::<std::collections::HashSet<_>>();
                moves.retain(|m| {
                    !m["to"]
                        .as_str()
                        .is_some_and(|s| keys.contains(&path_key(s)))
                });
                persist = old != moves.len();
                if persist && moves.is_empty() {
                    state.as_object_mut().unwrap().remove("presetMoves");
                }
            }
            json!({"ok":true})
        }
        "touch" => {
            let key = path_key(dir);
            let items = entries(&mut state, "recents");
            items.retain(|row| !same(&row["dir"], &key));
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            items.insert(0, json!({"dir":dir,"at":now}));
            items.truncate(12);
            json!(items)
        }
        _ if !CHANNELS.contains(&channel) => return Err("Unknown profile action".into()),
        _ if !valid && channel != "unhide" => {
            persist = false;
            match channel {
                "toggle-favorite" => json!({"ok":false,"message":"无效的游戏目录"}),
                "add-game" | "add-game-path" | "add-folder" => Value::Null,
                _ => json!(false),
            }
        }
        _ => {
            let key = path_key(dir);
            match channel {
                "toggle-favorite" => {
                    let exists = entries(&mut state, "favorites")
                        .iter()
                        .any(|v| same(v, &key));
                    let on = args.get(1).and_then(Value::as_bool).unwrap_or(!exists);
                    if on {
                        push(&mut state, "favorites", &key, first.clone());
                    } else {
                        remove(&mut state, "favorites", &key);
                    }
                    json!({"ok":true,"favorite":on})
                }
                "hide" => {
                    push(&mut state, "hidden", &key, first.clone());
                    json!(true)
                }
                "unhide" => {
                    remove(&mut state, "hidden", &key);
                    json!(true)
                }
                "add-folder" | "restore-scan-root" => {
                    let selected = if channel == "add-folder" {
                        Some(first.clone())
                    } else {
                        entries(&mut state, "excludedFolders")
                            .iter()
                            .find(|v| same(v, &key))
                            .cloned()
                    };
                    if let Some(item) = selected {
                        push(&mut state, "folders", &key, item);
                    }
                    remove(&mut state, "excludedFolders", &key);
                    remove(&mut state, "excludedRoots", &key);
                    if channel == "add-folder" {
                        first.clone()
                    } else {
                        json!(true)
                    }
                }
                "exclude-root" | "remove-folder" => {
                    let old = entries(&mut state, "folders")
                        .iter()
                        .find(|v| same(v, &key))
                        .cloned();
                    if let Some(item) = old {
                        push(&mut state, "excludedFolders", &key, item);
                    }
                    push(&mut state, "excludedRoots", &key, first.clone());
                    remove(&mut state, "folders", &key);
                    if let Some(rs) = roots.as_array_mut() {
                        rs.retain(|v| !same(v, &key));
                    }
                    json!(true)
                }
                "add-game" | "add-game-path" => {
                    if Path::new(dir).is_dir() {
                        push(&mut state, "manual", &key, first.clone());
                        remove(&mut state, "hidden", &key);
                        persist = before != state;
                        first.clone()
                    } else {
                        persist = false;
                        Value::Null
                    }
                }
                _ => return Err("Unknown profile action".into()),
            }
        }
    };
    let mut patch = json!({});
    for (key, v) in state.as_object().unwrap() {
        if before.get(key) != Some(v) {
            patch[key] = v.clone()
        }
    }
    let deleted = before
        .as_object()
        .unwrap()
        .keys()
        .filter(|key| state.get(*key).is_none())
        .collect::<Vec<_>>();
    Ok(json!({"value":value,"patch":patch,"deleted":deleted,"persist":persist,"roots":roots}))
}
