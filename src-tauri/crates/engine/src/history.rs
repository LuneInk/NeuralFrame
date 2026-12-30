//! Append-only operations and legacy manifest import. Clearing history sets a
//! cutoff without changing a backup or a game file.
use crate::{
    components::{hash, now, path_key, safe},
    storage,
};
use anyhow::{Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};
use uuid::Uuid;
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
pub(crate) fn date(v: &Value) -> Option<i64> {
    let t = v.as_str()?;
    DateTime::parse_from_rfc3339(t)
        .ok()
        .map(|d| d.timestamp_millis())
        .or_else(|| {
            NaiveDate::parse_from_str(t, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
                .map(|t| t.and_utc().timestamp_millis())
        })
}
fn key(row: &Value) -> String {
    format!(
        "{}|{}|{}",
        path_key(Path::new(s(&row["dir"]))),
        row["manifestDate"].as_str().unwrap_or("null"),
        s(&row["action"])
    )
}
fn count(v: &Value) -> usize {
    v.as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .map_or_else(|| rows(v).len(), |n| n as usize)
}
fn valid(row: &Value) -> bool {
    let optional = |v: &Value| v.is_null() || v.is_string();
    row["id"].is_string()
        && Path::new(s(&row["dir"])).is_absolute()
        && date(&row["date"]).is_some()
        && matches!(
            s(&row["action"]),
            "install" | "restore" | "recovery" | "component-update" | "component-rollback"
        )
        && ["name", "exe", "api", "route"]
            .iter()
            .all(|&k| optional(&row[k]))
        && ["replaced", "added"].iter().all(|&k| {
            row[k].is_null() || row[k].as_u64().is_some_and(|n| n <= 9_007_199_254_740_991)
        })
        && (row["files"].is_null()
            || row["files"].as_array().is_some_and(|a| {
                a.iter().all(|f| {
                    f["rel"].is_string()
                        && f["action"].is_string()
                        && ["before", "after", "beforeHash", "afterHash"]
                            .iter()
                            .all(|&k| optional(&f[k]))
                })
            }))
        && (row["configuration"].is_null()
            || row["configuration"]
                .as_object()
                .is_some_and(|c| c.values().all(optional)))
}
fn value(v: &Value) -> Value {
    if v == "" || v == false || v == 0 {
        Value::Null
    } else {
        v.clone()
    }
}
fn version(v: &Value) -> Value {
    if v == "0.0.0.0" {
        Value::Null
    } else {
        value(v)
    }
}
pub fn operation(dir: &Path, m: &Value, action: &str, name: Option<&str>) -> Value {
    let restore = action == "restore";
    let mut files = Vec::new();
    for f in rows(&m["replaced"]).iter().filter(|f| f["rel"].is_string()) {
        let old = version(if f["oldVersion"].is_null() {
            &f["version"]
        } else {
            &f["oldVersion"]
        });
        let new = version(&f["newVersion"]);
        let mut file = json!({"rel":f["rel"],"action":if restore{"restore"}else{"replace"},
            "before":if restore{&new}else{&old},"after":if restore{&old}else{&new}});
        if !s(&f["beforeHash"]).is_empty() && !s(&f["afterHash"]).is_empty() {
            file["beforeHash"] = f[if restore { "afterHash" } else { "beforeHash" }].clone();
            file["afterHash"] = f[if restore { "beforeHash" } else { "afterHash" }].clone();
        }
        files.push(file);
    }
    for f in rows(&m["added"]) {
        if let Some(rel) = f.as_str().or_else(|| f["rel"].as_str()) {
            files.push(json!({"rel":rel,"action":if restore{"remove"}else{"add"}}))
        }
    }
    let nr = &m["neuralRendering"];
    let fg = &m["mfg"];
    let mut config = json!({"neuralMode":value(&nr["mode"]),"neuralModelId":value(&nr["modelId"]),"mfgMode":value(&fg["mode"])});
    let resource = if s(&m["resourcePreset"]).is_empty() {
        "hardwareProfile"
    } else {
        "resourcePreset"
    };
    config[resource] = value(&m[resource]);
    for (field, section) in [("neuralRuntimeStack", nr), ("mfgRuntimeStack", fg)] {
        if !s(&section["runtimeStack"]).is_empty() {
            config[field] = section["runtimeStack"].clone()
        }
    }
    if fg["backend"] == "renodx-mfgunlock"
        && let Some(on) = fg["hdrCompatibility"].as_bool()
    {
        config["qualityGuardMode"] = json!(if on { "2" } else { "0" })
    }
    let fallback = dir.file_name().unwrap_or_default().to_string_lossy();
    json!({"id":Uuid::new_v4().to_string(),"name":name.filter(|n|!n.is_empty()).unwrap_or(&fallback),"dir":std::path::absolute(dir).unwrap_or(dir.to_owned()),
        "date":now(),"manifestDate":date(&m["date"]).map(|_|&m["date"]),"action":action,"undone":restore,"route":value(&m["route"]),
        "exe":value(&m["game"]["exe"]),"api":value(&m["game"]["api"]),"replaced":count(&m["replaced"]),"added":count(&m["added"]),
        "files":files,"configuration":config})
}
pub fn known_folders(state: &Value, games: &[Value]) -> Vec<Value> {
    let mut dirs: Vec<Value> = Vec::new();
    let mut ids = HashMap::new();
    let mut add = |p: &Path, name: Option<&str>| {
        if !p.is_absolute() {
            return;
        }
        let p = std::path::absolute(p).unwrap_or_else(|_| p.to_owned());
        let index = *ids.entry(path_key(&p)).or_insert(dirs.len());
        if index == dirs.len() {
            dirs.push(json!({}))
        }
        dirs[index]["dir"] = json!(p);
        if let Some(name) = name.filter(|s| !s.is_empty()) {
            dirs[index]["name"] = json!(name)
        }
    };
    for d in rows(&state["manual"]) {
        add(Path::new(s(d)), None)
    }
    for g in rows(&state["recents"]).iter().chain(
        state["scans"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.values()),
    ) {
        add(Path::new(s(&g["dir"])), None)
    }
    for d in rows(&state["folders"]) {
        let path = Path::new(s(d));
        if !path.is_absolute() {
            continue;
        }
        add(path, None);
        if let Ok(files) = fs::read_dir(path) {
            for f in files
                .flatten()
                .filter(|f| f.file_type().is_ok_and(|t| t.is_dir()))
            {
                add(&f.path(), None)
            }
        }
    }
    for g in games {
        add(Path::new(s(&g["dir"])), g["name"].as_str())
    }
    dirs
}
pub fn from_manifests(folders: &[Value], warning: &mut bool) -> Vec<Value> {
    let mut result = Vec::new();
    for folder in folders {
        let dir = Path::new(s(&folder["dir"]));
        let Ok(root) = safe(dir, "_DLSS5_Backup") else {
            continue;
        };
        if root.join("pending-switch.json").exists()
            || root.join("restore-checkpoint.json").exists()
        {
            continue;
        }
        let Ok(contents) = fs::read_dir(root) else {
            continue;
        };
        for file in contents
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|f| f.is_file()))
        {
            let name = file.file_name();
            let Some(suffix) = name.to_str().and_then(|n| n.strip_prefix("manifest.json")) else {
                continue;
            };
            let at = if let Some(t) = suffix
                .strip_prefix(".done-")
                .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            {
                let Some(d) = t
                    .parse::<i64>()
                    .ok()
                    .and_then(DateTime::<Utc>::from_timestamp_millis)
                else {
                    *warning = true;
                    continue;
                };
                Some(d.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            } else if matches!(suffix, "" | ".done") {
                None
            } else {
                continue;
            };
            let Ok(m) = crate::components::read_json(&file.path(), Value::Null) else {
                *warning = true;
                continue;
            };
            if m["version"] != 1
                || date(&m["date"]).is_none()
                || !m["replaced"].is_array()
                || !m["added"].is_array()
                || suffix.is_empty() && m["componentOnlySince"] == m["date"]
            {
                continue;
            }
            let mut row = operation(
                dir,
                &m,
                if suffix.is_empty() {
                    "install"
                } else {
                    "restore"
                },
                folder["name"].as_str(),
            );
            row["date"] = at.map(Value::String).unwrap_or_else(|| m["date"].clone());
            row["imported"] = json!(true);
            row["id"] = json!(format!("backup:{}", hash(key(&row))));
            if valid(&row) {
                result.push(row)
            } else {
                *warning = true
            }
        }
    }
    result
}
pub fn recents_from_manifests(state: &Value, games: &[Value]) -> Vec<Value> {
    let mut recent: Vec<Value> = Vec::new();
    let mut ids = HashMap::new();
    for row in from_manifests(&known_folders(state, games), &mut false) {
        let k = path_key(Path::new(s(&row["dir"])));
        let index = *ids.entry(k).or_insert(recent.len());
        let at = date(&row["date"]).unwrap_or_default();
        if recent.len() == index {
            recent.push(Value::Null)
        }
        if recent[index]["at"].as_i64().is_none_or(|n| n < at) {
            recent[index] = json!({"dir":row["dir"],"at":at});
        }
    }
    recent.sort_by_key(|r| std::cmp::Reverse(r["at"].as_i64()));
    recent.truncate(12);
    recent
}

struct Saved {
    rows: Vec<Value>,
    cutoff: i64,
    warning: bool,
}
pub struct History {
    path: PathBuf,
    pending: Mutex<Vec<Value>>,
}
impl History {
    pub fn new(profile: &Path) -> Self {
        Self {
            path: profile.join("history.jsonl"),
            pending: Mutex::default(),
        }
    }
    fn read(&self) -> Result<Saved> {
        let mut rows: Vec<Value> = Vec::new();
        let mut ids = HashMap::<String, usize>::new();
        let mut cutoff = 0;
        let mut warning = false;
        if self.path.try_exists()? {
            let meta = self.path.symlink_metadata()?;
            ensure!(
                meta.is_file() && !storage::is_redirect(&meta),
                "Invalid history file"
            );
            for line in BufReader::new(fs::File::open(&self.path)?).lines() {
                let line = line?;
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(row) = serde_json::from_str::<Value>(&line) else {
                    warning = true;
                    continue;
                };
                if row["type"] == "history-cleared"
                    && let Some(t) = date(&row["date"])
                {
                    rows.clear();
                    ids.clear();
                    warning = false;
                    cutoff = cutoff.max(t);
                    continue;
                }
                if !valid(&row) {
                    warning = true;
                    continue;
                }
                let pos = *ids.entry(s(&row["id"]).to_owned()).or_insert(rows.len());
                if pos == rows.len() {
                    rows.push(row)
                } else {
                    rows[pos] = row
                }
            }
        }
        Ok(Saved {
            rows,
            cutoff,
            warning,
        })
    }
    pub fn deployment_rows(&self) -> Result<Vec<Value>> {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let mut saved = self.read()?;
        ensure!(!saved.warning, "操作历史损坏，无法核实全部部署记录。");
        saved.rows.extend_from_slice(&pending);
        Ok(saved.rows)
    }
    pub fn clear(&self) -> Result<()> {
        let mut pending = self.pending.lock().unwrap();
        let content = json!({"type":"history-cleared","date":now()}).to_string() + "\n";
        storage::atomic_write(&self.path, content.as_bytes(), true)?;
        pending.clear();
        Ok(())
    }
    fn append(&self, rows: &[Value]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let parent = self.path.parent().unwrap();
        storage::verify_parents(parent)?;
        fs::create_dir_all(parent)?;
        if self.path.try_exists()? {
            let m = self.path.symlink_metadata()?;
            ensure!(
                m.is_file() && !storage::is_redirect(&m) && !storage::replace::linked(&self.path)?,
                "Invalid history file"
            );
        }
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let mut bytes = vec![b'\n'];
        for row in rows {
            serde_json::to_writer(&mut bytes, row)?;
            bytes.push(b'\n');
        }
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(())
    }
    pub fn record(
        &self,
        dir: &Path,
        manifest: &Value,
        action: &str,
        name: Option<&str>,
    ) -> Result<Value> {
        let row = operation(dir, manifest, action, name);
        let mut pending = self.pending.lock().unwrap();
        pending.push(row.clone());
        self.append(std::slice::from_ref(&row))?;
        pending.pop();
        Ok(row)
    }
    pub fn list(&self, folders: &[Value]) -> Value {
        let mut pending = self.pending.lock().unwrap();
        let Saved {
            mut rows,
            cutoff,
            mut warning,
        } = self.read().unwrap_or(Saved {
            rows: vec![],
            cutoff: 0,
            warning: true,
        });
        let ids = rows
            .iter()
            .map(|r| s(&r["id"]).to_owned())
            .collect::<HashSet<_>>();
        pending.retain(|r| !ids.contains(s(&r["id"])));
        rows.extend(pending.iter().cloned());
        let mut seen = rows.iter().map(key).collect::<HashSet<_>>();
        for row in from_manifests(folders, &mut warning) {
            if date(&row["date"]).is_some_and(|d| d > cutoff) && seen.insert(key(&row)) {
                pending.push(row.clone());
                rows.push(row)
            }
        }
        if self.append(&pending).is_ok() {
            pending.clear()
        } else {
            warning = true
        }
        rows.sort_by_cached_key(|r| std::cmp::Reverse(date(&r["date"])));
        json!({"rows":rows,"warning":warning})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_backups_while_clearing_imported_and_truncated_history() {
        let root = tempfile::tempdir().unwrap();
        let game = root.path().join("游戏");
        let backup = game.join("_DLSS5_Backup");
        fs::create_dir_all(&backup).unwrap();
        let m = json!({"version":1,"date":"2024-01-01T12:00:00.000Z","replaced":[{"rel":"foo.dll","oldVersion":"0.0.0.0","newVersion":"5","beforeHash":"before","afterHash":"after"}],"added":["bar.dll"]});
        let path = backup.join("manifest.json.done-1734500000123");
        fs::write(&path, m.to_string()).unwrap();
        let h = History::new(root.path());
        let state = json!({"manual":[game,game]});
        let folders = known_folders(&state, &[]);
        assert_eq!(folders.len(), 1);
        fs::write(backup.join("pending-switch.json"), "{}").unwrap();
        assert!(recents_from_manifests(&state, &[]).is_empty());
        fs::remove_file(backup.join("pending-switch.json")).unwrap();
        assert_eq!(
            recents_from_manifests(&state, &[])[0]["at"],
            1734500000123i64
        );
        fs::write(&h.path, "{\"partial\":").unwrap();
        let listed = h.list(&folders);
        assert_eq!(listed["warning"], true);
        assert_eq!(listed["rows"][0]["files"][0]["beforeHash"], "after");
        assert!(listed["rows"][0]["files"][0]["after"].is_null());
        assert_eq!(rows(&h.list(&folders)["rows"]).len(), 1);
        h.clear().unwrap();
        assert_eq!(h.list(&folders), json!({"rows":[],"warning":false}));
        assert!(path.exists());
        h.record(&game, &m, "install", Some("Game")).unwrap();
        assert_eq!(rows(&h.list(&folders)["rows"]).len(), 1);
    }
}
