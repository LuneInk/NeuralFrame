//! In-game overlay writes participate in the game transaction. Profile
//! receipts are published only once all reviewed game files are committed.
use super::*;
use std::collections::HashSet;

fn library(profile: &Path, builtin: &Path) -> Library {
    let file = if builtin.is_dir() {
        builtin.join("dlss5-lab-overlay.addon64")
    } else {
        builtin.to_owned()
    };
    let mut forbidden = vec![];
    if let Ok(exe) = std::env::current_exe()
        && let Some(root) = exe.parent()
    {
        forbidden.push(root.to_owned());
    }
    if let Some(root) = file.parent().and_then(Path::parent)
        && matches!(basename(root), "runtime" | "native-dev")
    {
        forbidden.push(root.to_owned());
    }
    Library::new(profile, &file, &forbidden)
}
pub fn prepare(profile: &Path, builtin: &Path, target: &Value, route: &str) -> Result<Value> {
    ensure!(
        target["bitness"] == 64
            && target["api"] == "dxgi"
            && target["apiLabel"] != "DirectX 10"
            && matches!(route, "native" | "feeder"),
        "The in-game overlay currently supports 64-bit DX11/DX12 only."
    );
    let lib = library(profile, builtin);
    let entry = lib.resolve("builtin")?;
    ensure!(
        entry["ready"] == true,
        "The overlay add-on is missing from this app: {}. Antivirus software removes it; restore it and add an exclusion, or reinstall DLSS 5 Swapper.",
        lib.builtin.display()
    );
    let dir = path(&target["path"])
        .parent()
        .ok_or_else(|| anyhow!("Invalid executable directory."))?;
    let key = path_key(dir);
    let sha = text(&entry["sha256"]);
    let file = destination(dir, sha, 64);
    let records = lib.records(Some(&mut vec![]))?;
    let mut previous = vec![];
    let mut tracked = false;
    for record in records
        .iter()
        .filter(|row| path_key(path(&row["directory"])) == key)
    {
        let old = path(&record["file"]);
        tracked |= path_key(old) == path_key(&file);
        if record["overlayId"] == "builtin" && record["sha256"] != sha {
            ensure!(
                !present(old)? || record["sha256"] == read_native(old)?.sha256,
                "Overlay was modified. Nothing was removed."
            );
            previous.push(record);
        }
    }
    let present = present(&file)?;
    ensure!(
        !present || tracked && read_native(&file)?.sha256 == sha,
        "An untracked or modified overlay already exists."
    );
    Ok(json!({"entry":entry,"file":file,"previous":previous,"alreadyPresent":present}))
}

pub fn attach(
    tx: &mut Transaction,
    profile: &Path,
    target: &Value,
    manifest: &mut Value,
    plan: &Value,
) -> Result<()> {
    let file = path(&plan["file"]);
    let relative = tx.relative(file)?;
    let exe = path(&target["path"]);
    let lib = library(profile, path(&plan["entry"]["file"]));
    let mut retired = HashSet::new();
    let mut old_ids = Vec::new();
    for previous in items(&plan["previous"]) {
        let id = text(&previous["id"]);
        let record = lib.installation(id)?;
        ensure!(
            record == *previous && record["overlayId"] == "builtin",
            "Invalid installation record."
        );
        let old = path(&record["file"]);
        ensure!(
            old.parent().map(path_key) == file.parent().map(path_key),
            "Invalid installation record."
        );
        if tx.exists(old) {
            ensure!(
                tx.digest(old)? == record["sha256"],
                "Overlay was modified. Nothing was removed."
            );
            tx.guarded_remove(old, &record["sha256"])?;
        }
        retired.insert(path_key(old));
        old_ids.push(id.to_owned());
    }
    let install = lib.plan(
        "builtin",
        exe,
        target["bitness"].as_u64(),
        plan["entry"]["sha256"].as_str(),
        Some(tx),
    )?;
    let record = install.record;
    ensure!(
        path_key(path(&record["file"])) == path_key(file),
        "Invalid installation directory."
    );
    let mut added = items(&manifest["added"])
        .iter()
        .filter(|f| !retired.contains(&path_key(&tx.root().join(path(f)))))
        .cloned()
        .collect::<Vec<_>>();
    if let Some(bytes) = install.data {
        tx.write_vacant(file, &bytes)?;
        if !added
            .iter()
            .any(|f| path_key(&tx.root().join(path(f))) == path_key(file))
        {
            added.push(json!(relative));
        }
    }
    let mut next = manifest.clone();
    next["added"] = json!(added);
    next["labOverlay"] = json!({"sha256":record["sha256"],"rel":relative,"recordId":record["id"],"route":manifest["route"],"architecture":64});
    tx.save_manifest(&next)?;
    if install.register || !old_ids.is_empty() {
        let id = text(&record["id"]).to_owned();
        tx.defer_external(&id, None, move || {
            if install.register {
                lib.register(&record).map_err(journal_error)?;
            }
            for old in old_ids {
                lib.forget_missing(&old).map_err(journal_error)?;
            }
            Ok(())
        })?;
    }
    *manifest = next;
    Ok(())
}

fn journal_error(error: anyhow::Error) -> JournalError {
    JournalError::Io(io::Error::other(error.to_string()))
}

pub fn cleanup_missing(profile: &Path, dir_of_exe: &Path) -> Result<()> {
    let lib = Library::new(profile, Path::new(""), &[]);
    let key = path_key(dir_of_exe);
    for record in lib.records(Some(&mut vec![]))? {
        if record["overlayId"] == "builtin" && path_key(path(&record["directory"])) == key {
            lib.forget_missing(text(&record["id"]))?;
        }
    }
    Ok(())
}
pub fn complete_feeder_config(text: &str) -> String {
    let mut result = text.to_string();
    for (key, value) in [("work_upscale", "0"), ("work_sharpness", "0.3")] {
        if !result
            .split(['\n', '\r'])
            .filter_map(|line| line.split_once('='))
            .any(|(k, _)| k.trim_matches([' ', '\t']).eq_ignore_ascii_case(key))
        {
            result.truncate(result.trim_end().len());
            result.push_str(&format!("\r\n{key}={value}\r\n"));
        }
    }
    result
}

// Validate every target against its current receipt before the first write.
// An offline drive must keep its receipt so that a later reset can retry.
impl Library {
    pub fn validate_for_restore(&self, record: &Value) -> Result<()> {
        let dir = path(&record["directory"]);
        ensure!(dir.exists(), "找不到游戏目录或还原备份");
        ensure!(
            recorded_directory(dir).is_some_and(|p| p.as_os_str() == dir.as_os_str()),
            "游戏目录已变化，请重新检查。"
        );
        ensure!(
            self.installation(text(&record["id"]))? == *record,
            "Invalid installation record."
        );
        let file = path(&record["file"]);
        ensure!(
            !present(file)? || read_native(file)?.sha256 == record["sha256"],
            "叠加层文件已被修改：{}",
            file.display()
        );
        Ok(())
    }
    pub fn stage_removal(&self, tx: &mut Transaction, record: &Value) -> Result<()> {
        let file = path(&record["file"]);
        if tx.exists(file) {
            tx.guarded_remove(file, &record["sha256"])?;
        }
        let id = text(&record["id"]).to_owned();
        let lib = self.clone();
        // A standalone overlay has no game manifest, and a successful
        // restore retires the active one. The receipt itself is retryable.
        tx.after_commit(move || lib.forget_missing(&id).map_err(journal_error));
        Ok(())
    }
}
