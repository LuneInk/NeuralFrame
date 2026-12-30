use super::{Context, absolute, reads, restorable, same};
use anyhow::{Result, ensure};
use neuralframe_engine::library::{cards, discover, key_for, moves};
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf};
use tauri::Manager;

pub(super) fn library(ctx: &Context<'_>) -> Result<Value> {
    let backend = ctx.backend;
    let generation = backend.view.lock().unwrap().generation;
    loop {
        let options = cards::discovery_options(&backend.snapshot());
        let found = discover(&options);
        // Discovery can overlap an install. Only migration and publication
        // must observe the latest committed profile and deployment receipts.
        let _writes = backend.wait_for_writes()?;
        let state = backend.snapshot();
        {
            let view = backend.view.lock().unwrap();
            if view.generation != generation {
                return Ok(json!(view.games));
            }
        }
        if cards::discovery_options(&state) != options {
            continue;
        }
        let roots = found.roots.iter().map(|dir| json!(dir)).collect();
        let games = cards::add_manual(found, &state);
        let pending = backend.mutate(|state| moves::begin(state, &games, &backend.profile))?;
        backend.mutate(|state| {
            moves::finish(state, &games, &backend.profile, &pending);
            Ok(())
        })?;
        let state = backend.snapshot();
        if cards::discovery_options(&state) != options {
            continue;
        }
        let items = cards::present(&state, &games);
        let mut view = backend.view.lock().unwrap();
        if view.generation == generation {
            ctx.app
                .state::<crate::artwork::Artwork>()
                .service
                .discover(generation, &items);
            view.games = items;
            view.roots = roots;
        }
        return Ok(json!(view.games));
    }
}

pub(super) fn scan_cards(ctx: &Context<'_>) -> Result<Value> {
    let manual = ctx.channel == "scan";
    let backend = ctx.backend;
    let arg = ctx.arg(0);
    let selected = if manual {
        std::slice::from_ref(arg)
    } else {
        arg.as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| anyhow::anyhow!("无效的游戏扫描目录"))?
    };
    ensure!(
        selected.len() <= 16 && selected.iter().all(|dir| absolute(dir).is_some()),
        "无效的游戏扫描目录"
    );
    let dirs: Vec<_> = selected.iter().filter_map(absolute).collect();
    let (generation, games) = {
        let view = backend.view.lock().unwrap();
        let games: Vec<_> = dirs
            .iter()
            .map(|dir| {
                view.games
                    .iter()
                    .find(|item| absolute(&item["dir"]).is_some_and(|path| same(path, dir)))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        (view.generation, games)
    };
    let state = backend.snapshot();
    let keys: Vec<_> = dirs.iter().map(|dir| key_for(dir)).collect();
    let prior: Vec<_> = keys.iter().map(|key| state["scans"][key].clone()).collect();
    drop(state);
    let mut cache = HashMap::new();
    let mut scans = Vec::new();
    for (i, dir) in dirs.iter().enumerate() {
        let row = cache.entry(&keys[i]).or_insert_with(|| {
            // Let the selected game run between cards in a large batch.
            let previous = if manual { &Value::Null } else { &prior[i] };
            reads::background(|| cards::scan_card(dir, &backend.profile, &games[i], previous))
        });
        scans.push(row.clone());
    }
    // Browsing results remain useful on a read-only profile. A cache write
    // cannot replace a newer manual rescan that completed during this walk.
    let _ = backend.mutate(|state| {
        if backend.view.lock().unwrap().generation != generation {
            return Ok(());
        }
        if !state["scans"].is_object() {
            state["scans"] = json!({});
        }
        for (i, key) in keys.iter().enumerate() {
            if !manual && state["scans"][key] != prior[i] {
                if !state["scans"][key].is_null() {
                    scans[i] = state["scans"][key].clone();
                }
            } else if scans[i]["reason"] != "error" {
                state["scans"][key] = scans[i].clone();
            }
        }
        Ok(())
    });
    let mut output: Vec<_> = scans
        .iter()
        .zip(&games)
        .map(|(row, game)| cards::present_card(row, game))
        .collect();
    Ok(if manual {
        output.remove(0)
    } else {
        Value::Array(output)
    })
}

pub(super) fn recents(ctx: &Context<'_>) -> Result<Value> {
    let state = ctx.backend.snapshot();
    let games = ctx.backend.view.lock().unwrap().games.clone();
    Ok(Value::Array(recent_games(&state, &games)))
}

fn recent_games(state: &Value, games: &[Value]) -> Vec<Value> {
    let excluded: Vec<_> = state["excludedRoots"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(absolute)
        .map(|root| PathBuf::from(neuralframe_engine::library::preference_key(root, None)))
        .collect();
    let mut rows: Vec<_> = state["recents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            let Some(dir) = absolute(&item["dir"]) else {
                return false;
            };
            let manual = state["manual"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(absolute)
                .any(|root| same(root, dir));
            let path = PathBuf::from(neuralframe_engine::library::preference_key(dir, None));
            dir.exists() && (manual || !excluded.iter().any(|root| path.starts_with(root)))
        })
        .cloned()
        .collect();
    if rows.is_empty() {
        rows = neuralframe_engine::history::recents_from_manifests(state, games);
    }
    let mut enriched = 0;
    for item in &mut rows {
        if enriched >= 9 {
            break;
        }
        let Some(dir) = absolute(&item["dir"]) else {
            continue;
        };
        if !games
            .iter()
            .filter_map(|game| absolute(&game["dir"]))
            .any(|known| same(known, dir))
        {
            continue;
        }
        enriched += 1;
        let Ok(file) =
            neuralframe_engine::storage::checked_child(dir, "_DLSS5_Backup/manifest.json")
        else {
            continue;
        };
        // A missing manifest clears both flags. An unreadable or invalid
        // manifest leaves the previously published row intact.
        let manifest = match std::fs::read(file) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(data) if data["version"] == 1 => data,
                _ => continue,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
            Err(_) => continue,
        };
        item["managed"] = json!(manifest.is_object());
        if let Some(route) = manifest.get("route") {
            item["route"] = route.clone();
        } else if let Some(fields) = item.as_object_mut() {
            fields.shift_remove("route");
        }
    }
    rows
}

fn labels(options: &Value) -> Value {
    let mut out = json!({});
    for (key, default) in [
        ("details", "View game details"),
        ("open", "Open game folder"),
        ("copy", "Copy folder path"),
        ("scan", "Rescan this game"),
        ("poster", "Change cover"),
        ("restore", "Restore originals"),
        ("hide", "Hide from library (keep files)"),
        ("cancel", "Cancel"),
        (
            "confirmRestore",
            "Restore the original files for this game?",
        ),
        (
            "restoreHint",
            "Close the game first. Files installed by Swapper will be removed and backed-up originals restored.",
        ),
    ] {
        out[key] = json!(
            options["labels"][key]
                .as_str()
                .filter(|s| !s.trim().is_empty()
                    && s.encode_utf16().count() <= 1000
                    && !s.contains('\0'))
                .unwrap_or(default)
        );
    }
    out
}

fn menu_entries(name: &str, labels: &Value, busy: bool, restorable: bool) -> Value {
    let mut entries = vec![json!({"label":name.replace('&',"&&"),"enabled":false})];
    for action in [
        "", "details", "open", "copy", "", "scan", "poster", "restore", "", "hide",
    ] {
        if action.is_empty() {
            entries.push(json!({"type":"separator"}));
            continue;
        }
        let enabled =
            matches!(action, "open" | "copy") || !busy && (action != "restore" || restorable);
        entries.push(json!({"id":action,"label":labels[action].as_str().unwrap_or_default().replace('&',"&&"),"enabled":enabled}));
    }
    Value::Array(entries)
}

pub(super) fn menu(ctx: &Context<'_>) -> Result<Value> {
    let Some(dir) = absolute(ctx.arg(0)) else {
        return Ok(Value::Null);
    };
    let Some(window) = ctx.app.get_webview_window("main") else {
        return Ok(Value::Null);
    };
    let name = ctx
        .backend
        .view
        .lock()
        .unwrap()
        .games
        .iter()
        .find(|game| absolute(&game["dir"]).is_some_and(|path| same(dir, path)))
        .and_then(|game| game["name"].as_str())
        .unwrap_or_else(|| dir.file_name().and_then(|s| s.to_str()).unwrap_or_default())
        .to_owned();
    let options = ctx.arg(1);
    let labels = labels(options);
    let busy = ctx.backend.busy() || options["busy"] == true;
    let entries = menu_entries(&name, &labels, busy, restorable(dir).unwrap_or(false));
    let mut request = json!({"entries":entries});
    let pos = &options["position"];
    if let (Some(x), Some(y)) = (pos["x"].as_f64(), pos["y"].as_f64()) {
        let size = window
            .inner_size()?
            .to_logical::<f64>(window.scale_factor()?);
        request["x"] = json!(x.clamp(0., (size.width - 1.).max(0.)).round());
        request["y"] = json!(y.clamp(0., (size.height - 1.).max(0.)).round());
    }
    let action = crate::platform::request(ctx.app, "menu", request)?;
    if action != "restore" {
        return Ok(action);
    }
    if busy
        || ctx.backend.busy()
        || ctx.app.get_webview_window("main").is_none()
        || !restorable(dir).unwrap_or(false)
    {
        return Ok(Value::Null);
    }
    let response = crate::platform::request(
        ctx.app,
        "confirm",
        json!({
            "type":"warning","title":labels["restore"],"message":labels["confirmRestore"],
            "detail":format!("{}\n{}\n\n{}",name,dir.display(),labels["restoreHint"].as_str().unwrap_or_default()),
            "buttons":[labels["restore"],labels["cancel"]],"defaultId":1,"cancelId":1,"noLink":true
        }),
    )?;
    Ok(if response["response"] == 0 {
        action
    } else {
        Value::Null
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recent_routes_follow_live_receipts_and_respect_the_nine_game_limit() -> Result<()> {
        let root = tempfile::tempdir()?;
        let excluded = root.path().join("Excluded");
        let manual = excluded.join("Manual");
        let mut saved = vec![
            json!({"dir":excluded}),
            json!({"dir":root.path().join("Missing")}),
        ];
        let mut games = vec![];
        for index in 0..10 {
            let dir = if index == 0 {
                manual.clone()
            } else {
                root.path().join(index.to_string())
            };
            let backup = dir.join("_DLSS5_Backup");
            std::fs::create_dir_all(&backup)?;
            let file = backup.join("manifest.json");
            match index {
                0 => (),
                1 => std::fs::write(&file, "invalid receipt")?,
                2 => std::fs::write(&file, r#"{"version":1}"#)?,
                _ => std::fs::write(&file, r#"{"version":1,"route":"native"}"#)?,
            }
            saved.push(json!({"dir":dir,"route":"old","managed":true}));
            games.push(json!({"dir":dir}));
        }
        let rows = recent_games(
            &json!({"excludedRoots":[excluded],"manual":[manual],"recents":saved}),
            &games,
        );
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[0], json!({"dir":manual,"managed":false}));
        assert_eq!(rows[1], saved[3]);
        assert_eq!(rows[2], json!({"dir":games[2]["dir"],"managed":true}));
        assert_eq!(rows[8]["route"], "native");
        assert_eq!(rows[9]["route"], "old");
        Ok(())
    }

    #[test]
    fn menu_preserves_literal_titles_and_busy_policy() {
        let l = labels(&json!({"labels":{"details":"详情","open":"  "}}));
        let entries = menu_entries("A&B", &l, true, true);
        assert_eq!(entries[0]["label"], "A&&B");
        assert_eq!(entries[2]["label"], "详情");
        assert_eq!(entries[2]["enabled"], false);
        assert_eq!(entries[3]["label"], "Open game folder");
        assert_eq!(entries[3]["enabled"], true);
        assert_eq!(entries[8]["enabled"], false);
        assert_eq!(menu_entries("Game", &l, false, true)[8]["enabled"], true);
    }
}
