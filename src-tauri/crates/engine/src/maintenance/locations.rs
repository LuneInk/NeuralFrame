//! Build reset and purge candidates from independent deployment records.
//! Never equate a missing drive with a successfully restored installation.
use super::{Path, Value, basename, json, path, text};
use crate::{
    components::{hash, path_key},
    history::date,
    library::{compare_names, moves},
    storage,
};
use anyhow::{Result, ensure};
use std::{collections::HashMap, fs, io, path::PathBuf};

pub fn has_backup(root: &Path) -> Result<bool> {
    let dir = storage::checked_child(root, "_DLSS5_Backup")?;
    let mut error = None;
    for name in [
        "manifest.json",
        "pending-switch.json",
        "restore-checkpoint.json",
    ] {
        let path = storage::checked_child(root, &format!("_DLSS5_Backup/{name}"))?;
        match fs::metadata(path) {
            Ok(data) if data.is_file() => return Ok(true),
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                error.get_or_insert(e);
            }
            _ => (),
        }
    }
    if dir.is_dir() && storage::restore::recoverable_manifest(root)?.is_some() {
        return Ok(true);
    }
    if let Some(error) = error {
        return Err(error.into());
    }
    Ok(false)
}

/// The original review store checked the move journal on every read. Batch
/// resets bypass the single-game IPC, so check both the plan and confirmation.
/// Standalone overlays may be several directories below the locked game.
pub fn check_reset_target(state: &Value, target: &Value) -> Result<()> {
    let dir = path(&target["dir"]);
    if target["gameFiles"] == true {
        return moves::assert_move_complete(state, dir);
    }
    for folder in crate::windows_path::resolve(dir).ancestors() {
        moves::assert_move_complete(state, folder)?;
    }
    Ok(())
}

/// Preserve games known only through the current library before clearing it.
/// The next session can then protect their installed and rollback packages.
pub fn remember_backups(profile: &Path, folders: &[Value], state: &Value) -> Result<()> {
    let store = crate::review::Review::new(profile);
    for item in folders {
        let dir = path(&item["dir"]);
        if !has_backup(dir)? {
            continue;
        }
        moves::assert_move_complete(state, dir)?;
        let mut record = store.read(dir)?;
        if let Some(when) = record["backupObservedAt"]
            .as_str()
            .filter(|v| !v.is_empty())
            && (record["lastApplied"].is_null()
                || record["lastApplied"]["at"]
                    .as_str()
                    .is_some_and(|last| when > last))
        {
            continue;
        }
        record["backupObservedAt"] = json!(crate::components::now());
        store.save(dir, &record)?;
    }
    Ok(())
}

#[derive(Default)]
struct Locations {
    rows: Vec<Value>,
    positions: HashMap<String, usize>,
}
impl Locations {
    fn add(&mut self, dir: &Path, name: &str, at: i64, deployed: bool) {
        if !dir.is_absolute() {
            return;
        }
        let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned());
        let index = *self
            .positions
            .entry(path_key(&dir))
            .or_insert(self.rows.len());
        let previous = self.rows.get(index).unwrap_or(&Value::Null);
        let previous_at = previous["at"].as_i64().unwrap_or_default();
        let name = if !name.is_empty() {
            name
        } else {
            previous["name"].as_str().unwrap_or_else(|| basename(&dir))
        };
        let deployed = if at >= previous_at {
            deployed
        } else {
            previous["deployed"] == true
        };
        let row = json!({"dir":dir,"name":name,"at":previous_at.max(at),"deployed":deployed});
        if index == self.rows.len() {
            self.rows.push(row)
        } else {
            self.rows[index] = row
        }
    }
}

pub fn collect(profile: &Path, folders: &[Value], history: &[Value]) -> Result<Vec<Value>> {
    let mut known = Locations::default();
    for folder in folders {
        known.add(path(&folder["dir"]), text(&folder["name"]), 0, false);
    }
    let moves = moves::read_moves(profile)?;
    for row in history {
        let dir = path(&row["dir"]);
        if !dir.is_absolute() {
            continue;
        }
        let at = date(&row["date"]).unwrap_or_default();
        let dir = moves::historic_directory(&moves, dir, at.max(0) as u64);
        let deployed = !matches!(text(&row["action"]), "restore" | "recovery");
        known.add(&dir, text(&row["name"]), at, deployed);
    }
    for group in ["component-management-v1", "component-library-v1/games"] {
        let folder = storage::checked_child(profile, group)?;
        let entries = match fs::read_dir(&folder) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            other => other?,
        };
        let mut files = entries.collect::<Result<Vec<_>, _>>()?;
        files.sort_by_key(|e| e.file_name());
        for entry in files {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !entry.file_type()?.is_file()
                || name.len() != 69
                || !name.ends_with(".json")
                || !name.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
            {
                continue;
            }
            let file = storage::checked_child(&folder, &name)?;
            let record: Value = serde_json::from_slice(&fs::read(file)?)?;
            let dir = path(&record["dir"]);
            ensure!(
                dir.is_absolute() && format!("{}.json", hash(path_key(dir))) == name,
                "无法核实游戏组件记录：{name}"
            );
            if let Some(observed) = date(&record["backupObservedAt"]) {
                known.add(dir, "", observed, true)
            }
            let last = &record["lastApplied"];
            let restored = last["request"]["kind"] == "restore";
            let deployed = !last.is_null()
                && !restored
                && record["receipts"]
                    .as_object()
                    .is_some_and(|receipts| !receipts.is_empty());
            let at = if deployed || restored {
                date(&last["at"]).unwrap_or_default()
            } else {
                0
            };
            known.add(dir, "", at, deployed);
        }
    }
    Ok(known.rows)
}

pub fn tracked(profile: &Path, history: &[Value]) -> Result<Vec<PathBuf>> {
    Ok(collect(profile, &[], history)?
        .into_iter()
        .filter(|row| row["deployed"] == true)
        .map(|row| path(&row["dir"]).to_owned())
        .collect())
}

pub fn candidates(known: &[Value], overlays: &[Value]) -> Vec<Value> {
    let mut targets = known
        .iter()
        .filter(|row| row["deployed"] == true || has_backup(path(&row["dir"])).unwrap_or(false))
        .map(|row| json!({"dir":row["dir"],"name":row["name"],"gameFiles":true,"overlays":[]}))
        .collect::<Vec<_>>();
    targets.sort_by_key(|row| std::cmp::Reverse(text(&row["dir"]).encode_utf16().count()));
    for overlay in overlays {
        let dir = path(&overlay["directory"]);
        let key = PathBuf::from(path_key(dir));
        let index = targets
            .iter()
            .position(|row| {
                let candidate = PathBuf::from(path_key(path(&row["dir"])));
                candidate == key || row["gameFiles"] == true && key.starts_with(candidate)
            })
            .unwrap_or_else(|| {
                let name = known
                    .iter()
                    .find(|row| Path::new(&path_key(path(&row["dir"]))) == key)
                    .and_then(|row| row["name"].as_str())
                    .unwrap_or_else(|| basename(dir));
                targets.push(json!({"dir":dir,"name":name,"gameFiles":false,"overlays":[]}));
                targets.len() - 1
            });
        targets[index]["overlays"]
            .as_array_mut()
            .unwrap()
            .push(overlay.clone());
    }
    targets.sort_by(|a, b| compare_names(text(&a["dir"]), text(&b["dir"]), false));
    targets
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_pending_move_blocks_only_its_backup_and_overlay_at_both_reset_steps() -> Result<()> {
        use crate::maintenance::reset::Reset;
        let temp = tempfile::tempdir()?;
        let profile = temp.path().join("Profile");
        let game = temp.path().join("Game");
        let sub = game.join("Binaries/Win64");
        let sibling = temp.path().join("GameTwo");
        fs::create_dir_all(&sub)?;
        fs::create_dir_all(&sibling)?;
        fs::create_dir_all(game.join("_DLSS5_Backup"))?;
        fs::write(game.join("_DLSS5_Backup/manifest.json"), b"original")?;
        let pending = json!({"knownGames":{"old":{"movingTo":temp.path().join("GAME/")}}});
        let games = vec![
            json!({"dir":game,"name":"Game","gameFiles":true}),
            json!({"dir":sub,"name":"Panel","gameFiles":false}),
            json!({"dir":sibling,"name":"Other","gameFiles":false}),
        ];
        assert!(remember_backups(&profile, &games, &pending).is_err());
        assert!(!crate::review::Review::new(&profile).file(&game)?.exists());
        let queue = Reset::default();
        let preview = |state: &Value| {
            queue.preview(
                || Ok(games.clone()),
                |row| {
                    check_reset_target(state, row)?;
                    Ok(json!({"signature":"reviewed"}))
                },
            )
        };
        let blocked = preview(&pending)?;
        for row in &blocked["games"].as_array().unwrap()[..2] {
            assert!(text(&row["error"]).contains("挪盘"));
        }
        assert!(blocked["games"][2]["error"].is_null());
        let ready = preview(&Value::Null)?;
        // A new migration may start after the user has opened the dialog.
        let result = queue.apply(
            &ready["token"],
            || Ok(vec![]),
            |_| {},
            |row, _| {
                check_reset_target(&pending, row)?;
                assert_eq!(row["dir"], json!(sibling));
                Ok(json!({"ok":true}))
            },
        );
        assert_eq!(result["ok"], false);
        assert_eq!(result["games"][2]["restored"], true);
        assert_eq!(
            fs::read(game.join("_DLSS5_Backup/manifest.json"))?,
            b"original"
        );
        Ok(())
    }

    #[test]
    fn local_only_and_pending_backups_survive_a_library_reset_until_restored() -> Result<()> {
        let root = tempfile::tempdir()?;
        let profile = root.path().join("profile");
        let review = crate::review::Review::new(&profile);
        let mut dirs = vec![];
        let mut folders = vec![];
        for name in [
            "manifest.json",
            "pending-switch.json",
            "restore-checkpoint.json",
        ] {
            let dir = root.path().join(format!("Game-{name}"));
            let backup = dir.join("_DLSS5_Backup");
            fs::create_dir_all(&backup)?;
            fs::write(backup.join(name), b"preserve")?;
            folders.push(json!({"dir":dir}));
            dirs.push(dir);
        }
        assert!(tracked(&profile, &[])?.is_empty());
        remember_backups(&profile, &folders, &Value::Null)?;
        let mut found = tracked(&profile, &[])?;
        found.sort();
        assert_eq!(found, dirs);
        let mut record = review.read(&dirs[0])?;
        let saved = record["backupObservedAt"].clone();
        remember_backups(&profile, &folders, &Value::Null)?;
        assert_eq!(review.read(&dirs[0])?["backupObservedAt"], saved);
        assert_eq!(
            fs::read(dirs[0].join("_DLSS5_Backup/manifest.json"))?,
            b"preserve"
        );
        record["lastApplied"] = json!({"request":{"kind":"restore"},"at":saved});
        review.save(&dirs[0], &record)?;
        assert!(!tracked(&profile, &[])?.contains(&dirs[0]));
        Ok(())
    }
    #[test]
    fn a_later_restore_wins_and_overlays_follow_the_deepest_game() {
        let profile = tempfile::tempdir().unwrap();
        let first = profile.path().join("Games");
        let second = first.join("Installed");
        let third = profile.path().join("Other");
        let history = [
            json!({"dir":first,"date":"2025-04-03","action":"install"}),
            json!({"dir":second,"date":"2025-04-04","action":"install"}),
            json!({"dir":third,"date":"2025-04-06","action":"restore"}),
            json!({"dir":third,"date":"2025-04-05","action":"install"}),
        ];
        let rows = collect(profile.path(), &[], &history).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            tracked(profile.path(), &history).unwrap(),
            vec![first, second.clone()]
        );
        let groups = candidates(
            &rows,
            &[
                json!({"directory":second.join("Binaries/Win64")}),
                json!({"directory":third}),
            ],
        );
        assert_eq!(groups.len(), 3);
        let group = groups.iter().find(|g| path(&g["dir"]) == second).unwrap();
        assert_eq!(super::super::items(&group["overlays"]).len(), 1);
        assert_eq!(groups.iter().filter(|g| g["gameFiles"] == false).count(), 1);
    }
}
