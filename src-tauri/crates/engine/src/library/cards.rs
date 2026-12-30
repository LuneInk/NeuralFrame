//! Presentation data for library cards. Previous scans remain useful before
//! a rescan, and a catalog update can enrich titles without walking the game.
use super::{
    Game, Library, Options, aliases, basename, dedupe, inspection, key, key_for, moves,
    preferences::hash_path, routes, version::Version,
};
use crate::{artwork, pe::Pe, storage};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const SCAN_RULES: u64 = 12;

fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn dirs(v: &Value) -> impl Iterator<Item = &Path> {
    rows(v).iter().filter_map(Value::as_str).map(Path::new)
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

pub fn discovery_options(state: &Value) -> Options {
    Options {
        folders: dirs(&state["folders"]).map(Path::to_owned).collect(),
        excluded_roots: dirs(&state["excludedRoots"]).map(Path::to_owned).collect(),
        scan_drives: state["autoScanDrives"] == true,
        manual_only: std::env::var("NEURALFRAME_MANUAL_ONLY").as_deref() == Ok("1"),
    }
}

pub fn add_manual(library: Library, state: &Value) -> Vec<Value> {
    let mut games = library.games;
    games.extend(
        dirs(&state["manual"])
            .filter(|dir| dir.exists())
            .map(|dir| Game::new("Added by hand", dir.to_owned(), basename(dir))),
    );
    dedupe(games).into_iter().map(|game| json!(game)).collect()
}

fn title_key(game: &Value) -> Option<String> {
    if game.is_null() || game["launcher"] == "Steam" || !rows(&game["searchAliases"]).is_empty() {
        return None;
    }
    Some(hash_path(
        &json!([game["launcher"], game["storeId"], game["name"]]).to_string(),
    ))
}

fn cached_card(row: &Value, game: &Value) -> Value {
    if row["rules"] != SCAN_RULES {
        return Value::Null;
    }
    let mut row = row.clone();
    row.as_object_mut().unwrap().remove("searchAliases");
    if text(&row["exe"]).is_empty() {
        return row;
    }
    let Some(id) = title_key(game) else {
        return row;
    };
    if row["titleKey"] != id || row.get("titleLookup").is_none() {
        row["titlePending"] = json!(true);
        return row;
    }
    let aliases = aliases::verified_title(text(&row["titleLookup"]));
    if !aliases.is_empty() {
        row["searchAliases"] = json!(aliases);
    }
    row
}

pub fn present(state: &Value, games: &[Value]) -> Vec<Value> {
    let hidden: HashSet<_> = dirs(&state["hidden"]).map(key).collect();
    let favorites: HashSet<_> = dirs(&state["favorites"]).map(key).collect();
    let moves: HashMap<_, _> = rows(&state["presetMoves"])
        .iter()
        .filter_map(|item| Some((key(Path::new(item["to"].as_str()?)), &item["from"])))
        .collect();
    let mut items = vec![];
    for game in games {
        let Some(dir) = game["dir"].as_str().map(Path::new) else {
            continue;
        };
        let location = key(dir);
        if hidden.contains(&location) {
            continue;
        }
        let id = key_for(dir);
        let launcher = text(&game["launcher"]);
        let store_id = moves::store_id(game);
        let search = if game["searchAliases"].is_array() {
            game["searchAliases"].clone()
        } else {
            let key = if launcher == "Xbox" {
                text(&game["productId"])
            } else {
                text(&game["id"])
            };
            json!(aliases::search(
                launcher,
                key,
                text(&game["name"]),
                text(&game["epicSlug"]),
                game["manifestTitle"] == true
            ))
        };
        let mut view = json!({"key":id,"launcher":launcher,"appid":if launcher=="Steam" {&game["id"]} else {&Value::Null},
            "storeId":store_id,"favorite":favorites.contains(&location),"name":game["name"],"searchAliases":search,"dir":dir});
        if let Some(previous) = moves.get(&location) {
            view["movedFrom"] = (*previous).clone();
        }
        let art = artwork::card(state, game);
        view.as_object_mut()
            .unwrap()
            .extend(art.as_object().unwrap().clone());
        view["cached"] = cached_card(&state["scans"][&id], &view);
        items.push(view);
    }
    items
}

pub fn title_evidence(root: &Path, rel: &str, bits: Option<u32>) -> Value {
    if !rel.to_ascii_lowercase().ends_with(".exe") {
        return json!({});
    }
    let Ok(exe) = storage::checked_child(root, rel) else {
        return json!({});
    };
    let Some(mut pe) = Pe::open(&exe).ok().flatten() else {
        return json!({});
    };
    let Some(bits) = bits.or_else(|| pe.bitness(false, true)) else {
        return json!({});
    };
    if bits == 64 {
        if key(&exe).ends_with(r"silverpalace\binaries\win64\silverpalaceclient-win64-shipping.exe")
        {
            return json!({"clientTitle":"Silver Palace"});
        }
        if basename(&exe).eq_ignore_ascii_case("AzurPromilia.exe")
            && let Some(dir) = exe.parent()
            && storage::checked_child(dir, "AzurPromilia_Data").is_ok_and(|file| file.is_dir())
        {
            return json!({"clientTitle":"Azur Promilia"});
        }
    }
    json!({"productName":Version::read(&mut pe).product()})
}

pub fn feeder_host_runtime(root: &Path, exe: &Value, name: &str) -> Option<Value> {
    if exe["bitness"] != 32 {
        return None;
    }
    let feature = match name {
        "nvngx_dlss.dll" => "sr",
        "nvngx_dlssnr.dll" => "nr",
        _ => return None,
    };
    let dir = Path::new(exe["path"].as_str()?).parent()?;
    let file = storage::checked_child(dir, &format!("host64/{name}")).ok()?;
    let rel = file.strip_prefix(root).ok()?;
    let mut pe = Pe::open(&file).ok()??;
    if pe.bitness(true, false) != Some(64) {
        return None;
    }
    let version = Version::read(&mut pe);
    if !version.matches_nvidia(feature) {
        return None;
    }
    Some(json!({"path":file,"rel":rel,"name":name,"version":version.number(),"bitness":64}))
}

fn enrich(root: &Path, game: &Value, row: &mut Value, id: &str, chosen: &Value) {
    let rel = text(&row["exe"]);
    let evidence = if chosen["encrypted"] != true {
        title_evidence(root, rel, chosen["bitness"].as_u64().map(|n| n as u32))
    } else {
        Value::Null
    };
    let title = evidence["clientTitle"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            aliases::executable_title(text(&game["name"]), text(&evidence["productName"]), rel)
        });
    row["titleKey"] = json!(id);
    row["titleLookup"] = json!(title);
    row.as_object_mut().unwrap().remove("searchAliases");
}

pub fn scan_card(root: &Path, profile: &Path, game: &Value, previous: &Value) -> Value {
    let title = title_key(game);
    if let Some(id) = title.as_deref()
        && previous["rules"] == SCAN_RULES
        && !text(&previous["exe"]).is_empty()
        && (previous["titleKey"] != id || previous.get("titleLookup").is_none())
    {
        let mut row = previous.clone();
        // Cached architecture may itself be out of date. Re-check the PE.
        enrich(root, game, &mut row, id, &Value::Null);
        return row;
    }
    let scan = inspection::browse_game(root, profile);
    let chosen = &scan["chosen"];
    let dlss = if scan["primaryDlss"].is_null() {
        feeder_host_runtime(root, chosen, "nvngx_dlss.dll").unwrap_or_default()
    } else {
        scan["primaryDlss"].clone()
    };
    let mut seen = HashSet::new();
    let exes: Vec<_> = rows(&scan["exeCandidates"])
        .iter()
        .filter_map(|exe| exe["rel"].as_str())
        .filter(|rel| chosen["rel"] != *rel && rel.to_ascii_lowercase().ends_with(".exe"))
        .map(|rel| basename(Path::new(rel)))
        .filter(|name| seen.insert(*name))
        .collect();
    let mut row = json!({"dir":root,"ok":!chosen.is_null(),"installable":!routes::routes_for(chosen).is_empty(),
        "api":chosen["apiLabel"],"bitness":chosen["bitness"],"dx12":chosen["apiLabel"]=="DirectX 12","exe":chosen["rel"],
        "reason":scan["emptyReason"],"dlss":dlss["version"],"hasDlss":!dlss.is_null(),"managed":!scan["install"].is_null(),
        "addon":scan["addonPresent"].is_string(),"optiscaler":scan["install"]["optiscaler"]["installed"]==true,
        "reshade":scan["reshade"]["version"],"scannedAt":moves::now(),"rules":SCAN_RULES});
    if !exes.is_empty() {
        row["exes"] = json!(exes);
    }
    if let Some(id) = title {
        enrich(root, game, &mut row, &id, chosen);
    }
    row
}

pub fn present_card(row: &Value, game: &Value) -> Value {
    if row["titleKey"].is_string() {
        cached_card(row, game)
    } else {
        row.clone()
    }
}
