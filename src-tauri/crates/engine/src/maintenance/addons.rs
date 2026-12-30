//! Add-on identity matches the previously persisted build and path IDs.
//! Never use those truncated identifiers to authorize installation or export.
use super::*;
use crate::{
    components::path_key,
    library::{
        inspection::{find_source_addon, stamp},
        key_for,
        version::Version,
    },
    runtime, storage,
};
use anyhow::{Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::PathBuf,
    sync::{LazyLock, Mutex},
};

const INTERNAL: [&str; 4] = [
    "dlss5-lab-overlay.addon64",
    "dlss5-zh-cn.addon32",
    "dlss5-zh-cn.addon64",
    "dlss5-feed-helper.addon64",
];

fn internal(file: &Path) -> bool {
    INTERNAL
        .iter()
        .any(|name| basename(file).eq_ignore_ascii_case(name))
}
fn allowed(file: &Path) -> bool {
    let name = basename(file).to_ascii_lowercase();
    (name.ends_with(".addon") || name.ends_with(".addon64")) && !internal(file)
}
#[derive(Clone)]
struct Metadata {
    stamp: String,
    id: String,
    version: Option<String>,
    size: u64,
}
fn metadata(file: &Path) -> Option<Metadata> {
    use sha1::{Digest, Sha1};
    static CACHE: LazyLock<Mutex<HashMap<String, Metadata>>> = LazyLock::new(Default::default);
    let key = path_key(file);
    let signature = stamp(file);
    if let Some(identity) = &signature
        && let Some(old) = CACHE
            .lock()
            .ok()?
            .get(&key)
            .filter(|m| m.stamp == *identity)
    {
        return Some(old.clone());
    }
    let mut input = fs::File::open(file).ok()?;
    if !input.metadata().ok()?.is_file() {
        return None;
    }
    let mut size = 0;
    let mut hash = Sha1::new();
    let mut buf = [0; 32768];
    loop {
        let n = input.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        size += n as u64;
    }
    let id = format!(
        "{:016x}",
        u64::from_be_bytes(hash.finalize()[..8].try_into().ok()?)
    );
    let version = Version::open(file)
        .number()
        .filter(|v| v != "0.0.0.0" && !v.is_empty());
    let result = Metadata {
        stamp: signature.clone().unwrap_or_default(),
        id,
        version,
        size,
    };
    if signature.is_some() && signature == stamp(file) {
        let mut cache = CACHE.lock().ok()?;
        if cache.len() >= 512 {
            cache.clear()
        }
        cache.insert(key, result.clone());
    }
    Some(result)
}
pub fn describe(file: &Path) -> Option<Value> {
    if internal(file) {
        return None;
    }
    let meta = metadata(file)?;
    let mut build = match meta.id.as_str() {
        "76e8a0c90a6b99a7" => return None,
        "189efdee6a327833" => json!({"name":"Stable (previous)"}),
        "0c0a02578d2aadf2" => json!({"name":"v4.6 (previous)"}),
        "88116071ef689864" => json!({"name":"v4.7","shipped":true}),
        _ => json!({}),
    };
    build["id"] = json!(meta.id);
    build["path"] = json!(file);
    build["file"] = json!(basename(file));
    build["label"] = build["name"]
        .as_str()
        .map_or_else(|| build["file"].clone(), |v| json!(v));
    build["size"] = json!(meta.size);
    build["version"] = json!(meta.version);
    Some(build)
}
fn stored(state: &Value) -> Vec<&Path> {
    let entries = state["addons"]
        .as_array()
        .map_or_else(|| std::slice::from_ref(&state["addon"]), Vec::as_slice);
    entries
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(Path::new)
        .collect()
}
pub fn replacement(state: &Value, addon: &Path) -> Option<PathBuf> {
    if addon.as_os_str().is_empty() {
        return None;
    }
    let base = basename(addon).to_lowercase();
    stored(state)
        .into_iter()
        .find(|f| basename(f).to_lowercase() == base && describe(f).is_some())
        .map(Path::to_owned)
}
pub fn companions(state: &Value, addon: &Path) -> Vec<PathBuf> {
    if addon.as_os_str().is_empty() {
        return vec![];
    }
    let mut taken = HashSet::from([basename(addon).to_lowercase()]);
    let mut files = vec![];
    for file in stored(state) {
        let name = basename(file).to_lowercase();
        if !taken.contains(&name) && describe(file).is_some() {
            taken.insert(name);
            files.push(file.to_owned());
        }
    }
    files
}
fn parent(file: &Path) -> &str {
    file.parent().map(basename).unwrap_or_default()
}
pub fn pick(file: &Path) -> Value {
    let Some(row) = describe(file) else {
        return json!({"error":"unreadable"});
    };
    json!({"path":file,"file":row["file"],"size":row["size"],"version":row["version"],"suggestedName":parent(file)})
}
pub fn library(state: &Value, payload: &Path, folders: &[PathBuf]) -> Vec<Value> {
    let integrated = find_source_addon(payload);
    let build = integrated.as_deref().and_then(describe);
    let base = integrated
        .as_deref()
        .map_or("renodx-dlss5.addon64", basename)
        .to_lowercase();
    let selected: HashSet<_> = stored(state).into_iter().map(key_for).collect();
    let mut rows = vec![];
    let mut seen = HashSet::new();
    let mut add = |file: &Path, own: Option<&Value>| {
        if !allowed(file) {
            return;
        }
        let mut row = match describe(file) {
            Some(build) => build,
            None if own.is_some() && !file.exists() => {
                json!({"path":file,"file":basename(file),"missing":true})
            }
            None => return,
        };
        if let Some(own) = own {
            row["custom"] = json!(true);
            row["id"] = json!(format!("custom:{}", path_key(file)));
            row["label"] = json!(
                own["name"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| parent(file))
            );
            row["notes"] = if items(&own["notes"]).is_empty() {
                Value::Null
            } else {
                own["notes"].clone()
            };
            row["warn"] = if text(&own["tag"]).is_empty() {
                Value::Null
            } else {
                own["tag"].clone()
            };
            row["caution"] = Value::Null;
            row["shipped"] = json!(false);
        } else if row["shipped"] == true || build.as_ref().is_some_and(|b| b["id"] == row["id"]) {
            return;
        }
        if !seen.insert(text(&row["id"]).to_owned()) {
            return;
        }
        row["active"] = json!(selected.contains(&key_for(file)));
        row["replaces"] = json!(basename(file).to_lowercase() == base);
        rows.push(row);
    };
    for folder in folders {
        if let Ok(entries) = fs::read_dir(folder) {
            for entry in entries.flatten() {
                add(&entry.path(), None)
            }
        }
    }
    for own in items(&state["addonFiles"]) {
        add(path(&own["path"]), Some(own));
    }
    rows
}
fn set_stored(state: &mut Value, addons: Value) {
    if let Some(map) = state.as_object_mut() {
        map.remove("addon");
    }
    state["addons"] = addons;
}
pub fn toggle(state: &mut Value, file: &Path, on: bool, rows: &[Value]) -> Value {
    let wanted = key_for(file);
    let mut result = json!({"ok":true});
    let mut list = stored(state);
    if on {
        let Some(row) = rows
            .iter()
            .find(|r| key_for(path(&r["path"])) == wanted && r["missing"] != true)
        else {
            return json!({"ok":false,"message":"That build is no longer there"});
        };
        let name = basename(file).to_lowercase();
        if let Some(prev) = list
            .iter()
            .find(|p| key_for(p) != wanted && basename(p).to_lowercase() == name)
        {
            result["replaced"] = json!(basename(prev));
        }
        list.retain(|p| basename(p).to_lowercase() != name);
        list.push(path(&row["path"]));
    } else {
        list.retain(|p| key_for(p) != wanted);
    }
    let next = json!(list);
    set_stored(state, next);
    result
}
fn rows_except(state: &Value, file: &Path) -> Vec<Value> {
    let key = key_for(file);
    items(&state["addonFiles"])
        .iter()
        .filter(|e| key_for(path(&e["path"])) != key)
        .cloned()
        .collect()
}
pub fn validate(entry: &Value) -> Result<()> {
    let file = path(&entry["path"]);
    ensure!(
        allowed(file) && describe(file).is_some(),
        "That build is no longer there"
    );
    Ok(())
}
pub fn save(state: &mut Value, entry: &Value) -> Result<()> {
    validate(entry)?;
    let file = path(&entry["path"]);
    let mut entries = rows_except(state, file);
    let trimmed = |key: &str| entry[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let notes: Vec<_> = text(&entry["description"])
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    entries.push(json!({"path":file,"name":trimmed("name"),"tag":trimmed("tag"),"notes":notes}));
    state["addonFiles"] = json!(entries);
    Ok(())
}
pub fn remove(state: &mut Value, file: &Path) {
    state["addonFiles"] = json!(rows_except(state, file));
    let key = key_for(file);
    let next = json!(
        stored(state)
            .into_iter()
            .filter(|f| key_for(f) != key)
            .collect::<Vec<_>>()
    );
    set_stored(state, next);
}
pub fn export_monitor(bundled: &Path, bits: u64, output: &Path) -> Result<()> {
    use sha2::{Digest, Sha256};
    ensure!(matches!(bits, 32 | 64), "无效的插件位数。");
    let name = format!("dlss5-zh-cn.addon{bits}");
    let entry = items(&runtime::catalog()["packs"])
        .iter()
        .find(|p| p["id"] == "localization")
        .and_then(|p| {
            items(&p["files"])
                .iter()
                .find(|f| basename(path(&f["path"])) == name)
        })
        .ok_or_else(|| anyhow::anyhow!("内置 F7 插件校验失败。"))?;
    let bytes = fs::read(bundled.join(path(&entry["path"])))?;
    ensure!(
        entry["size"] == bytes.len() && entry["sha256"] == format!("{:x}", Sha256::digest(&bytes)),
        "内置 F7 插件校验失败。"
    );
    storage::atomic_write(output, &bytes, true)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_and_builds_keep_different_identities_and_stale_imports_can_be_removed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let dropped = dir.path().join("addons");
        let payload = dir.path().join("payload");
        fs::create_dir_all(&dropped)?;
        fs::create_dir_all(&payload)?;
        let base = payload.join("renodx-dlss5.addon64");
        let a = dropped.join("one.addon64");
        let b = dropped.join("two.addon64");
        let extra = dir.path().join("one.addon64");
        let internal = dropped.join("dlss5-lab-overlay.addon64");
        fs::write(&base, b"builtin")?;
        fs::write(&a, b"custom")?;
        fs::copy(&a, &b)?;
        fs::copy(&a, &extra)?;
        fs::copy(&base, dropped.join("copy.addon64"))?;
        fs::write(&internal, b"internal")?;
        let mut state = json!({"addon":a});
        assert!(save(&mut state, &json!({"path":internal})).is_err());
        save(
            &mut state,
            &json!({"path":extra,"name":" custom ","description":"a  \r\n  b\n"}),
        )?;
        save(&mut state, &json!({"path":base}))?;
        let rows = library(&state, &payload, std::slice::from_ref(&dropped));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1]["notes"], json!(["a", "b"]));
        assert_eq!(rows[2]["replaces"], true);
        assert_eq!(
            toggle(&mut state, &extra, true, &rows),
            json!({"ok":true,"replaced":"one.addon64"})
        );
        assert!(state.get("addon").is_none());
        assert_eq!(companions(&state, &base), std::slice::from_ref(&extra));
        assert_eq!(toggle(&mut state, &base, true, &rows), json!({"ok":true}));
        assert_eq!(replacement(&state, &base), Some(base.clone()));
        fs::remove_file(&extra)?;
        let rows = library(&state, &payload, &[dropped]);
        assert_eq!(rows[1]["missing"], true);
        assert_eq!(toggle(&mut state, &extra, true, &rows)["ok"], false);
        remove(&mut state, &extra);
        assert_eq!(state["addons"], json!([base]));
        Ok(())
    }
    #[test]
    fn f7_invalid_payload_preserves_the_chosen_file() -> Result<()> {
        let root = tempfile::tempdir()?;
        let output = root.path().join("selected");
        fs::write(&output, b"previous")?;
        for bits in [32, 64] {
            let pack = items(&runtime::catalog()["packs"])
                .iter()
                .find(|p| p["id"] == "localization")
                .unwrap();
            let file = items(&pack["files"])
                .iter()
                .find(|f| basename(path(&f["path"])) == format!("dlss5-zh-cn.addon{bits}"))
                .unwrap();
            let source = root.path().join(path(&file["path"]));
            fs::create_dir_all(source.parent().unwrap())?;
            fs::write(source, b"bad")?;
            assert_eq!(
                export_monitor(root.path(), bits, &output)
                    .unwrap_err()
                    .to_string(),
                "内置 F7 插件校验失败。"
            );
        }
        assert_eq!(fs::read(output)?, b"previous");
        Ok(())
    }
}
