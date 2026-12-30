//! A verified launcher identity can carry a game's settings across drives.
//! Persist the move intent before copying receipts. A failed or interrupted
//! migration stays pending so it cannot silently replace a destination record.
use super::{key, key_for, preference_key, resolve};
use crate::storage::{self, checked_child, registration, restore};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const HISTORY: &str = "deployment-moves-v1.json";
const RECORDS: [&str; 2] = ["component-management-v1", "component-library-v1/games"];
const BACKUP: &str = "_DLSS5_Backup/manifest.json";

fn path(value: &Value) -> Option<&Path> {
    value
        .as_str()
        .map(Path::new)
        .filter(|path| path.is_absolute())
}

fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn same(value: &Value, dir: &Path) -> bool {
    path(value).is_some_and(|p| key(p) == key(dir))
}

fn read_json(file: &Path) -> Result<Option<Value>> {
    match fs::read(file) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn write_json(file: &Path, data: &Value) -> Result<()> {
    storage::atomic_write(file, &serde_json::to_vec(data)?, true)?;
    Ok(())
}

pub fn read_moves(profile: &Path) -> Result<Vec<Value>> {
    let Some(value) = read_json(&checked_child(profile, HISTORY)?)? else {
        return Ok(vec![]);
    };
    let entries = value.as_array().context("游戏挪盘记录损坏")?;
    for entry in entries {
        let reg = &entry["registry"];
        ensure!(
            path(&entry["from"]).is_some()
                && path(&entry["to"]).is_some()
                && entry["at"].is_number()
                && entry["id"].is_string()
                && (reg.is_null()
                    || (path(&reg["owner"]).is_some()
                        && reg["exe"].is_string()
                        && reg["backup"].is_string())),
            "游戏挪盘记录损坏"
        );
    }
    Ok(entries.clone())
}

pub fn historic_directory(moves: &[Value], dir: &Path, at: u64) -> PathBuf {
    let mut current = dir.to_owned();
    for entry in moves {
        if entry["at"].as_f64().is_some_and(|time| at as f64 <= time)
            && same(&entry["from"], &current)
            && let Some(to) = path(&entry["to"])
        {
            current = to.to_owned();
        }
    }
    current
}

pub fn registry_owner(moves: &[Value], dir: &Path, manifest: &Value) -> Option<PathBuf> {
    let last = moves
        .iter()
        .rfind(|entry| same(&entry["from"], dir) || same(&entry["to"], dir))?;
    let proof = &last["registry"];
    let owner = path(&proof["owner"])?;
    if !same(&last["to"], dir)
        || proof["exe"] != manifest["game"]["exe"]
        || proof["backup"] != manifest["backupPrefix"].as_str().unwrap_or_default()
    {
        return None;
    }
    let latest = moves
        .iter()
        .rfind(|entry| same(&entry["registry"]["owner"], owner))?;
    std::ptr::eq(last, latest).then(|| owner.to_owned())
}

pub use crate::profile::vulkan_directory;

pub fn checked_layer(profile: &Path, info: &Value) -> Result<PathBuf> {
    let target = vulkan_directory(profile);
    ensure!(
        info["owned"] == true
            && same(&info["dir"], &target)
            && (info["manifest"].is_null()
                || ["ReShade64.json", "ReShade32.json"]
                    .iter()
                    .any(|n| same(&info["manifest"], &target.join(n)))),
        "Vulkan layer directory does not match this application profile"
    );
    let parent = target.parent().context("errUnsafeTarget")?;
    for file in [
        "ReShade64.dll",
        "ReShade64.json",
        "ReShade32.dll",
        "ReShade32.json",
        "installs.json",
    ] {
        checked_child(parent, &format!("reshade-vulkan/{file}"))?;
    }
    Ok(target)
}

fn manifest_at_move(dir: &Path) -> Result<Value> {
    if let Some(pending) = read_json(&checked_child(dir, "_DLSS5_Backup/pending-switch.json")?)?
        && pending["phase"] != "external-commit"
    {
        let files = pending["files"].as_array().context("游戏事务记录损坏")?;
        if let Some((index, item)) = files.iter().enumerate().find(|(_, item)| {
            item["rel"]
                .as_str()
                .is_some_and(|s| Path::new(s) == Path::new(BACKUP))
        }) {
            if item["existed"] != true {
                return Ok(Value::Null);
            }
            let folder = pending["folder"].as_str().context("游戏事务记录损坏")?;
            let snapshot = format!("{folder}/{index}.bin");
            ensure!(
                folder
                    .strip_prefix("_DLSS5_Backup/.transactions/")
                    .is_some_and(|name| !name.is_empty()
                        && name.bytes().all(|b| b.is_ascii_digit()
                            || (b'a'..=b'f').contains(&b)
                            || b == b'-'))
                    && item["snapshot"] == snapshot,
                "游戏事务记录损坏"
            );
            return read_json(&checked_child(dir, &snapshot)?)?.context("游戏事务记录损坏");
        }
    }
    if let Some(manifest) = read_json(&checked_child(dir, BACKUP)?)? {
        ensure!(manifest["version"] == 1, "errBackupInvalid");
        return Ok(manifest);
    }
    Ok(restore::recoverable_manifest(dir)?
        .map(|v| v["manifest"].clone())
        .unwrap_or_default())
}

pub fn record_deployment_move(
    profile: &Path,
    from: &Path,
    to: &Path,
    id: Option<&str>,
    at: u64,
) -> Result<()> {
    let mut moves = read_moves(profile)?;
    if id.map_or_else(
        || key(&historic_directory(&moves, from, 0)) == key(to),
        |id| moves.iter().any(|m| m["id"] == id),
    ) {
        return Ok(());
    }
    let mut entry = json!({"id":id.map(str::to_owned).unwrap_or_else(|| Uuid::new_v4().to_string()),"at":at,"from":from,"to":to});
    let manifest = manifest_at_move(to)?;
    let reg = &manifest["legacyRegistry"];
    if reg["owned"] == true && reg["version"] == 1 {
        let origin = if reg["key"] == registration::namespace(from) {
            Some(from.to_owned())
        } else {
            registry_owner(&moves, from, &manifest)
        };
        if let Some(owner) = origin
            && reg["key"] == registration::namespace(&owner)
            && let Some(exe) = manifest["game"]["exe"].as_str()
            && (manifest["backupPrefix"].is_null() || manifest["backupPrefix"].is_string())
        {
            checked_child(to, exe)?;
            entry["registry"] = json!({"owner":owner,"exe":exe,"backup":manifest["backupPrefix"].as_str().unwrap_or_default()});
        }
    }
    if manifest["vulkanLayer"]["owned"] == true {
        let target = checked_layer(profile, &manifest["vulkanLayer"])?;
        let receipt = checked_child(&target, "installs.json")?;
        if let Some(data) = read_json(&receipt)? {
            let list = data["games"]
                .as_array()
                .context("Invalid Vulkan layer ownership record")?;
            ensure!(
                list.iter().all(|v| path(v).is_some()),
                "Invalid Vulkan layer ownership record"
            );
            if list.iter().any(|v| same(v, from)) {
                let mut games: Vec<_> = list
                    .iter()
                    .filter(|s| !same(s, from) && !same(s, to))
                    .cloned()
                    .collect();
                games.push(json!(to));
                write_json(&receipt, &json!({"version":1,"games":games}))?;
            }
        }
    }
    moves.push(entry);
    write_json(&checked_child(profile, HISTORY)?, &Value::Array(moves))
}

pub fn assert_move_complete(state: &Value, dir: &Path) -> Result<()> {
    ensure!(
        !state["knownGames"]
            .as_object()
            .is_some_and(|items| items.values().any(|item| same(&item["movingTo"], dir))),
        "游戏挪盘记录尚未迁移完成，请刷新游戏库后重试。"
    );
    Ok(())
}

fn identity(game: &Value) -> Option<String> {
    let launcher = game["launcher"].as_str()?.trim().to_lowercase();
    if !matches!(
        launcher.as_str(),
        "steam" | "epic games" | "gog" | "ubisoft" | "xbox"
    ) {
        return None;
    }
    let id = store_id(game);
    let id = id.as_str()?.trim().to_lowercase();
    (!id.is_empty()).then(|| format!("{launcher}:{id}"))
}

pub(super) fn store_id(game: &Value) -> Value {
    let mut id = &game["storeId"];
    if id.is_null() {
        id = &game["id"];
    }
    if id.is_null()
        && game["launcher"]
            .as_str()
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("steam"))
    {
        id = &game["appid"];
    }
    if id.is_number() {
        json!(id.to_string())
    } else {
        id.clone()
    }
}

fn volume(dir: &Path) -> Option<String> {
    let dir = resolve(dir);
    let root = dir.ancestors().last()?;
    root.exists().then(|| root.to_string_lossy().to_lowercase())
}

fn relative_exes(root: &Path) -> Vec<PathBuf> {
    let mut queue = VecDeque::from([(root.to_owned(), 0)]);
    let mut found = Vec::new();
    let mut budget = 2500;
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if budget == 0 {
                return found;
            }
            budget -= 1;
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if storage::is_redirect(&meta) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if meta.is_dir()
                && depth < 6
                && !matches!(
                    name.as_str(),
                    "_dlss5_backup"
                        | "_dlss5master_backup"
                        | "reshade-shaders"
                        | "host64"
                        | "node_modules"
                        | ".git"
                        | "paks"
                        | "movies"
                        | "screenshots"
                        | "saved"
                        | "logs"
                        | "mods"
                        | "_redist"
                        | "redist"
                        | "directx"
                )
            {
                queue.push_back((entry.path(), depth + 1));
            } else if meta.is_file()
                && name.ends_with(".exe")
                && let Ok(rel) = entry.path().strip_prefix(root)
                && !rel.to_string_lossy().starts_with("..")
            {
                found.push(rel.to_owned());
            }
        }
    }
    found
}

fn component_record(profile: &Path, folder: &str, dir: &Path) -> Result<PathBuf> {
    let id = crate::components::hash(preference_key(dir, None));
    Ok(checked_child(profile, &format!("{folder}/{id}.json"))?)
}

fn configured(state: &Value, profile: &Path, dir: &Path, exes: &[PathBuf]) -> bool {
    if !state["posters"][key_for(dir)].is_null()
        || rows(&state["favorites"]).iter().any(|item| same(item, dir))
    {
        return true;
    }
    if ["optiscalerVersion", "apiOverrides", "reshadeProxy"]
        .iter()
        .any(|field| state[*field].get(preference_key(dir, None)).is_some())
    {
        return true;
    }
    if exes.iter().any(|rel| {
        let id = preference_key(dir, Some(&dir.join(rel)));
        state["apiOverrides"].get(&id).is_some() || state["reshadeProxy"].get(&id).is_some()
    }) {
        return true;
    }
    RECORDS
        .iter()
        .any(|folder| component_record(profile, folder, dir).map_or(true, |file| file.exists()))
}

fn rename_field(map: &mut Value, from: &str, to: &str, dir: Option<&Path>, discard: bool) {
    if from == to {
        return;
    }
    let Some(map) = map.as_object_mut() else {
        return;
    };
    if map.contains_key(to) {
        if discard {
            map.remove(from);
        }
        return;
    }
    if let Some(mut old) = map.remove(from) {
        if let Some(dir) = dir
            && old.is_object()
        {
            old["dir"] = json!(dir);
        }
        map.insert(to.to_owned(), old);
    }
}

fn migrate_state(state: &mut Value, plan: &Plan) {
    let from = &plan.from;
    let to = &plan.to;
    let old = key_for(from);
    let new = key_for(to);
    for name in ["posters", "art", "scans"] {
        if let Some(map) = state.get_mut(name) {
            rename_field(
                map,
                &old,
                &new,
                (name == "scans").then_some(to.as_path()),
                false,
            );
        }
    }
    for name in ["favorites", "hidden", "recents"] {
        let Some(list) = state.get_mut(name).and_then(Value::as_array_mut) else {
            continue;
        };
        let matches = |item: &Value, dir: &Path| {
            if name == "recents" {
                same(&item["dir"], dir)
            } else {
                same(item, dir)
            }
        };
        if let Some(i) = list.iter().position(|entry| matches(entry, from)) {
            if list.iter().any(|entry| matches(entry, to)) {
                list.remove(i);
            } else if name == "recents" {
                list[i]["dir"] = json!(to);
            } else {
                list[i] = json!(to);
            }
        }
    }
    for name in ["optiscalerVersion", "apiOverrides", "reshadeProxy"] {
        if let Some(map) = state.get_mut(name) {
            rename_field(
                map,
                &preference_key(from, None),
                &preference_key(to, None),
                None,
                false,
            );
            if name == "optiscalerVersion" {
                continue;
            }
            for rel in &plan.exes {
                rename_field(
                    map,
                    &preference_key(from, Some(&from.join(rel))),
                    &preference_key(to, Some(&to.join(rel))),
                    None,
                    true,
                );
            }
        }
    }
    if !state["presetMoves"].is_array() {
        state["presetMoves"] = json!([]);
    }
    let chain = state["presetMoves"].as_array_mut().unwrap();
    if let Some(last) = chain.iter_mut().find(|item| same(&item["to"], from)) {
        last["to"] = json!(to);
    } else {
        chain.push(json!({"from":from,"to":to}));
    }
}

fn migrate_records(profile: &Path, plan: &Plan) -> Result<()> {
    let mut originals = Vec::new();
    for folder in RECORDS {
        let source = component_record(profile, folder, &plan.from)?;
        let dest = component_record(profile, folder, &plan.to)?;
        let Some(mut record) = read_json(&source)? else {
            continue;
        };
        ensure!(
            same(&record["dir"], &plan.from),
            "组件记录与原游戏目录不匹配"
        );
        let original = record.clone();
        record["dir"] = json!(resolve(&plan.to));
        for field in [
            "/lastApplied/request/exePath",
            "/lock/configuration/exePath",
        ] {
            if let Some(exe) = record.pointer_mut(field)
                && let Some(file) = path(exe)
                && key(file).starts_with(key(&plan.from))
            {
                let rel: PathBuf = resolve(file)
                    .iter()
                    .skip(resolve(&plan.from).iter().count())
                    .collect();
                if !rel.as_os_str().is_empty() && !rel.to_string_lossy().starts_with("..") {
                    *exe = json!(plan.to.join(rel));
                }
            }
        }
        if let Some(existing) = read_json(&dest)? {
            ensure!(existing == record, "新目录已有不同的组件记录");
        } else {
            let mut temp =
                tempfile::NamedTempFile::new_in(dest.parent().context("errUnsafeTarget")?)?;
            temp.write_all(&serde_json::to_vec(&record)?)?;
            temp.as_file().sync_all()?;
            temp.persist_noclobber(&dest)?;
        }
        originals.push((source, original));
    }
    // A restart can repeat this operation after any of the durable steps.
    record_deployment_move(profile, &plan.from, &plan.to, Some(&plan.id), plan.at)?;
    for (source, original) in originals {
        ensure!(
            read_json(&source)?.as_ref() == Some(&original),
            "游戏组件记录在挪盘时已变更"
        );
        fs::remove_file(source)?;
    }
    Ok(())
}

pub struct Plan {
    from: PathBuf,
    to: PathBuf,
    id: String,
    at: u64,
    exes: Vec<PathBuf>,
}

pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Save the state returned by this phase before calling finish. Never guess a
/// destination when multiple copies exist or the original drive is offline.
pub fn begin(state: &mut Value, games: &[Value], profile: &Path) -> Result<Vec<Plan>> {
    let mut current = HashMap::new();
    let mut unique = HashMap::new();
    for game in games {
        if let Some(dir) = path(&game["dir"]) {
            current.insert(key(dir), game);
            if let Some(id) = identity(game) {
                unique
                    .entry(id)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(dir));
            }
        }
    }
    let known = &state["knownGames"];
    for item in rows(&state["presetMoves"]) {
        let (Some(from), Some(to)) = (path(&item["from"]), path(&item["to"])) else {
            continue;
        };
        if let Some(target) = current.get(&key(to))
            && let Some(id) = identity(target)
            && unique
                .get(&id)
                .and_then(|entry| *entry)
                .is_some_and(|dir| key(dir) == key(to))
            && identity(&known[key_for(to)]) == Some(id)
            && known[key_for(from)].is_null()
            && !from.exists()
            && to.exists()
        {
            record_deployment_move(profile, from, to, None, now())?;
        }
    }
    let mut seen = HashSet::new();
    let mut ambiguous = HashSet::new();
    let mut previous = HashSet::new();
    let mut claimed = HashSet::new();
    let mut plans = vec![];
    let Some(known) = state.get_mut("knownGames").and_then(Value::as_object_mut) else {
        return Ok(plans);
    };
    for entry in known.values() {
        if let Some(dir) = path(&entry["dir"])
            && let Some(id) = identity(entry)
        {
            if !seen.insert(id.clone()) {
                ambiguous.insert(id.clone());
            }
            previous.insert((id, key(dir)));
        }
    }
    let keys: Vec<_> = known.keys().cloned().collect();
    for record in keys {
        let entry = &state["knownGames"][&record];
        let Some(from) = path(&entry["dir"]) else {
            continue;
        };
        if current.contains_key(&key(from)) || from.exists() {
            continue;
        }
        let Some(volume) = volume(from) else {
            continue;
        };
        if entry["volume"]
            .as_str()
            .is_some_and(|v| !v.is_empty() && v != volume)
        {
            continue;
        }
        let Some(id) = identity(entry) else {
            continue;
        };
        if ambiguous.contains(&id) {
            continue;
        }
        let Some(to) = unique.get(&id).and_then(|slot| *slot) else {
            continue;
        };
        if key(from) == key(to) || claimed.contains(&key(to)) || previous.contains(&(id, key(to))) {
            continue;
        }
        if !entry["movingTo"].is_null() && !same(&entry["movingTo"], to) {
            continue;
        }
        let exes = relative_exes(to);
        if entry["movingTo"].is_null() && configured(state, profile, to, &exes) {
            continue;
        }
        let pending = same(&entry["movingTo"], to) && entry["moveId"].is_string();
        let id = if pending {
            entry["moveId"].as_str().unwrap().to_owned()
        } else {
            Uuid::new_v4().to_string()
        };
        let at = if pending {
            entry["moveTime"].as_u64().unwrap_or_else(now)
        } else {
            now()
        };
        let plan = Plan {
            from: from.to_owned(),
            to: to.to_owned(),
            id,
            at,
            exes,
        };
        let entry = &mut state["knownGames"][&record];
        entry["movingTo"] = json!(plan.to);
        entry["moveId"] = json!(plan.id);
        entry["moveTime"] = json!(plan.at);
        claimed.insert(key(to));
        plans.push(plan);
    }
    Ok(plans)
}

pub fn finish(state: &mut Value, games: &[Value], profile: &Path, plans: &[Plan]) {
    for plan in plans {
        let old = key_for(&plan.from);
        if state["knownGames"][&old]["moveId"] != plan.id
            || !same(&state["knownGames"][&old]["movingTo"], &plan.to)
            || plan.from.exists()
            || !plan.to.exists()
            || migrate_records(profile, plan).is_err()
        {
            continue;
        }
        migrate_state(state, plan);
        state["knownGames"].as_object_mut().unwrap().remove(&old);
    }
    let blocked: HashSet<_> = state["knownGames"]
        .as_object()
        .into_iter()
        .flat_map(|entries| entries.values())
        .filter_map(|item| path(&item["movingTo"]).map(key))
        .collect();
    for game in games {
        let Some(dir) = path(&game["dir"]) else {
            continue;
        };
        if identity(game).is_none() || blocked.contains(&key(dir)) || !dir.exists() {
            continue;
        }
        let id = key_for(dir);
        let mut entry = json!({"dir":dir,"launcher":game["launcher"],"storeId":store_id(game),"name":game["name"]});
        if let Some(volume) = volume(dir) {
            entry["volume"] = json!(volume);
        }
        if !state["knownGames"].is_object() {
            state["knownGames"] = json!({});
        }
        if entry
            .as_object()
            .unwrap()
            .iter()
            .any(|(field, value)| state["knownGames"][&id].get(field) != Some(value))
        {
            state["knownGames"][id] = entry;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_legacy_preset_moves_survive_equivalent_windows_spellings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path().join("Profile");
        let from = temp.path().join("Old");
        let to = temp.path().join("Game");
        let saved = to.join(r"Binaries\..\");
        fs::create_dir(&profile)?;
        fs::create_dir_all(to.join("Binaries"))?;
        let game = json!({"dir":to,"launcher":"Steam","id":"123","name":"Example"});
        let known = json!({"dir":saved,"launcher":" steam ","appid":123});
        assert_eq!(identity(&known), identity(&game));
        let mut state = json!({"knownGames":{},"presetMoves":[{"from":from,"to":saved}]});
        state["knownGames"][key_for(&to)] = known;
        // Even when the path matches, a second copy makes this ambiguous.
        let mut other = game.clone();
        other["dir"] = json!(temp.path().join("Other"));
        begin(&mut state, &[game.clone(), other], &profile)?;
        assert!(read_moves(&profile)?.is_empty());
        for _ in 0..2 {
            let plans = begin(&mut state, std::slice::from_ref(&game), &profile)?;
            assert!(plans.is_empty());
            finish(&mut state, std::slice::from_ref(&game), &profile, &plans);
        }
        let records = read_moves(&profile)?;
        assert_eq!(records.len(), 1);
        assert_eq!(key(&historic_directory(&records, &from, 0)), key(&to));
        Ok(())
    }

    #[test]
    fn resumes_after_conflicting_record_without_overwriting_the_destination() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("Profile");
        let from = temp.path().join("Old");
        let to = temp.path().join("New");
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(to.join("Bin")).unwrap();
        fs::write(to.join(r"Bin\Game.exe"), []).unwrap();
        let mut state = json!({"favorites":[from],"apiOverrides":{},"scans":{}});
        state["scans"][key_for(&from)] = json!({"dir":from,"rules":12});
        state["apiOverrides"][preference_key(&from, Some(&from.join(r"Bin\Game.exe")))] =
            json!("d3d12");
        let old = json!({"dir":from,"launcher":"Steam","name":"Game","id":"123"});
        let new = json!({"dir":to,"launcher":"Steam","name":"Game","id":"123"});
        fs::create_dir(&from).unwrap();
        finish(&mut state, &[old], &profile, &[]);
        fs::remove_dir(&from).unwrap();
        let games = [new];
        let source = component_record(&profile, RECORDS[0], &from).unwrap();
        let dest = component_record(&profile, RECORDS[0], &to).unwrap();
        write_json(
            &source,
            &json!({"dir":from,"lastApplied":{"request":{"exePath":from.join(r"Bin\Game.exe")}}}),
        )
        .unwrap();
        let plans = begin(&mut state, &games, &profile).unwrap();
        assert_eq!(plans.len(), 1);
        let intent = plans[0].id.clone();
        write_json(&dest, &json!({"dir":to,"owner":"other"})).unwrap();
        finish(&mut state, &games, &profile, &plans);
        assert!(source.is_file());
        assert_eq!(read_json(&dest).unwrap().unwrap()["owner"], "other");
        assert!(assert_move_complete(&state, &to).is_err());
        fs::remove_file(&dest).unwrap();
        let plans = begin(&mut state, &games, &profile).unwrap();
        assert_eq!(plans[0].id, intent);
        finish(&mut state, &games, &profile, &plans);
        assert!(assert_move_complete(&state, &to).is_ok());
        assert!(!source.exists());
        assert_eq!(
            read_json(&dest).unwrap().unwrap()["lastApplied"]["request"]["exePath"],
            json!(to.join(r"Bin\Game.exe"))
        );
        assert_eq!(state["scans"][key_for(&to)]["dir"], json!(to));
        assert_eq!(
            state["apiOverrides"][preference_key(&to, Some(&to.join(r"Bin\Game.exe")))],
            "d3d12"
        );
        assert_eq!(state["favorites"][0], json!(to));
        assert_eq!(state["presetMoves"], json!([{"from":from,"to":to}]));
        assert!(begin(&mut state, &games, &profile).unwrap().is_empty());
        assert_eq!(read_moves(&profile).unwrap().len(), 1);
    }

    #[test]
    fn registry_ownership_expires_when_a_later_install_uses_the_original_namespace() {
        let original = Path::new(r"C:\Game");
        let moved = Path::new(r"D:\Game");
        let proof = json!({"owner":original,"exe":"Client.exe","backup":"b1"});
        let mut moves = vec![json!({"from":original,"to":moved,"registry":proof,"at":12})];
        let manifest = json!({"game":{"exe":"Client.exe"},"backupPrefix":"b1"});
        assert_eq!(
            registry_owner(&moves, moved, &manifest).as_deref(),
            Some(original)
        );
        assert_eq!(historic_directory(&moves, original, 11), moved);
        assert_eq!(historic_directory(&moves, original, 13), original);
        moves.push(json!({"from":original,"to":"E:\\Game","registry":proof,"at":30}));
        assert!(registry_owner(&moves, moved, &manifest).is_none());
    }
}
