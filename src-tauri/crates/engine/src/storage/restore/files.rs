//! Check every original and every target *before* changing the first file.
//! Subsequent writes recheck the observed bytes. The final pass takes place
//! while the complete transaction can still be rolled back.
use super::*;
use crate::{
    hardware::enhanced,
    storage::{deployment::binary, wuwa},
};

#[derive(Default)]
pub struct RestoreOptions<'a> {
    pub archived: bool,
    pub bind_originals: bool,
    pub expected: &'a [Value],
    pub added: &'a [Value],
}

#[derive(Default)]
struct Plan {
    bindings: Vec<Value>,
    added: Vec<Value>,
    prior: HashMap<String, Value>,
    before: HashMap<String, Value>,
    already: HashSet<String>,
    shared: HashSet<String>,
    originals: HashSet<String>,
    additions: Vec<String>,
    leftovers: Vec<(String, String)>,
}

fn changed(rel: &str) -> anyhow::Error {
    interrupted(format!(
        "目标文件在恢复期间已被外部修改，已保留当前文件：{rel}"
    ))
}
fn backup_changed(rel: &str) -> anyhow::Error {
    interrupted(format!("原始文件备份与中断记录不一致：{rel}"))
}
fn fingerprint(tx: &Transaction, file: &Path) -> Result<Value> {
    if !tx.exists(file) {
        return Ok(Value::Null);
    }
    if !tx.is_file(file) {
        return Err(JournalError::Unsafe.into());
    }
    Ok(json!(tx.digest(file)?))
}

pub fn checked_original_hash(tx: &Transaction, manifest: &Value, row: &Value) -> Result<String> {
    let rel = text(&row["rel"]);
    let file = original_path(tx.root(), manifest, rel)?;
    if !tx.is_file(&file) {
        return Err(
            JournalError::Rejected("errBackupInvalid", format!("缺少原始文件备份：{rel}")).into(),
        );
    }
    let hash = tx.digest(&file)?;
    if row
        .get("originalSha256")
        .is_some_and(|value| *value != hash)
    {
        return Err(JournalError::Rejected(
            "errBackupInvalid",
            format!("原始备份与首次备份记录不一致，请检查：{rel}"),
        )
        .into());
    }
    Ok(hash)
}

pub(super) fn shared(tx: &Transaction, manifest: &Value, rel: &str) -> bool {
    wuwa::is_shared_config(tx, manifest, rel) || enhanced::is_shared_config(tx, manifest, rel)
}

fn merge_shared(tx: &mut Transaction, manifest: &Value, rel: &str) -> Result<bool> {
    if wuwa::restore_shared_config(tx, manifest, rel)? {
        return Ok(true);
    }
    enhanced::restore_shared_config(tx, manifest, rel)
}

impl Plan {
    fn observe(
        &mut self,
        tx: &Transaction,
        manifest: &Value,
        options: &RestoreOptions<'_>,
        rel: &str,
        mut binding: Option<&mut Value>,
        shared: bool,
    ) -> Result<()> {
        let path = tx.safe(rel)?;
        let name = key(&path);
        if self.before.contains_key(&name) {
            return Ok(());
        }
        let current = fingerprint(tx, &path)?;
        self.before.insert(name.clone(), current.clone());
        if shared {
            self.shared.insert(name);
            return Ok(());
        }
        if current.is_null() {
            return Ok(());
        }
        let previous = self.prior.get(&name);
        if let Some(item) = binding.as_mut() {
            if item["sha256"] == current {
                if previous.is_some() {
                    self.already.insert(name);
                }
                return Ok(());
            }
            if options.bind_originals && !options.archived {
                item["deployedSha256"] = current.clone();
            }
        }
        let installed = journal::installed(manifest, rel);
        if options.archived
            || (installed.is_some() && binary(rel))
            || (binding.is_some() && !self.prior.is_empty())
        {
            let prior = previous.and_then(|v| v.get("deployedSha256"));
            if installed == Some(&current) || prior == Some(&current) {
                return Ok(());
            }
            if binding.is_some() && installed.is_none() && prior.is_none() {
                return Err(interrupted(format!(
                    "旧记录缺少目标指纹，请先核对并另存该文件，再移出游戏目录后重新预览：{rel}"
                )));
            }
            return Err(changed(rel));
        }
        Ok(())
    }

    fn verify(&self, tx: &Transaction, path: &Path, rel: &str) -> Result<&Value> {
        let before = self.before.get(&key(path)).ok_or_else(|| changed(rel))?;
        if *before != fingerprint(tx, path)? {
            return Err(changed(rel));
        }
        Ok(before)
    }

    fn prepare(tx: &Transaction, manifest: &Value, options: &RestoreOptions<'_>) -> Result<Self> {
        let mut plan = Plan::default();
        for item in options.expected {
            let rel = text(&item["rel"]);
            let saved = tx.safe(text(&item["backup"]))?;
            if !tx.is_file(&saved) || item["sha256"] != tx.digest(&saved)? {
                return Err(backup_changed(rel));
            }
            if plan
                .prior
                .insert(key(&tx.safe(rel)?), item.clone())
                .is_some()
            {
                return Err(invalid());
            }
        }
        let mut replacements = HashMap::new();
        for row in rows(&manifest["replaced"]) {
            let rel = text(&row["rel"]);
            let name = key(&tx.safe(rel)?);
            if !plan.originals.insert(name.clone()) {
                return Err(invalid());
            }
            replacements.insert(name.clone(), row);
            ownership::check_consumer(tx, manifest, rel, Some(row), false)?;
            enhanced::check_model(tx, manifest, rel, Some(row))?;
            let source = original_path(tx.root(), manifest, rel)?;
            let hash = checked_original_hash(tx, manifest, row)?;
            if let Some(expected) = plan.prior.get(&name)
                && (key(&tx.safe(text(&expected["backup"]))?) != key(&source)
                    || expected["sha256"] != hash)
            {
                return Err(backup_changed(rel));
            }
            let mut binding = json!({"rel":rel,"backup":tx.relative(&source)?,"sha256":hash});
            let is_shared =
                optiscaler::shared::external(tx, manifest, row)? || shared(tx, manifest, rel);
            plan.observe(tx, manifest, options, rel, Some(&mut binding), is_shared)?;
            plan.bindings.push(binding);
        }
        let mut seen = plan.originals.clone();
        for rel in rows(&manifest["added"]) {
            let rel = text(rel);
            let name = key(&tx.safe(rel)?);
            if !seen.insert(name.clone()) {
                continue;
            }
            ownership::check_consumer(tx, manifest, rel, replacements.get(&name).copied(), false)?;
            enhanced::check_model(tx, manifest, rel, None)?;
            let is_shared = shared(tx, manifest, rel);
            plan.observe(tx, manifest, options, rel, None, is_shared)?;
            plan.additions.push(rel.to_owned());
            if !is_shared
                && options.bind_originals
                && !options.archived
                && binary(rel)
                && journal::installed(manifest, rel).is_none()
            {
                let current = &plan.before[&name];
                let prior = options
                    .added
                    .iter()
                    .find(|v| tx.safe(text(&v["rel"])).is_ok_and(|p| key(&p) == name));
                if !current.is_null() {
                    if prior.is_none() && !plan.prior.is_empty() {
                        return Err(interrupted(format!(
                            "旧恢复记录没有该插件的指纹，请先核对并另存该文件，再移出游戏目录后重新预览：{rel}"
                        )));
                    }
                    if prior.is_some_and(|v| v["sha256"] != *current) {
                        return Err(changed(rel));
                    }
                }
                if prior.is_none() {
                    plan.added.push(json!({"rel":rel,"sha256":current}));
                }
            }
        }
        for dir in rows(&manifest["addedDirs"]) {
            tx.safe(text(dir))?;
        }
        let exe = tx.safe(text(&manifest["game"]["exe"]))?;
        let bin = exe.parent().ok_or_else(invalid)?;
        let hook = &manifest["reshade"];
        let mut names: Vec<&str> = rows(&hook["filesAdded"]).iter().map(text).collect();
        if !options.archived && hook["installedByUs"] == true && hook["file"].is_string() {
            names.extend([
                text(&hook["file"]),
                "ReShade.ini",
                "ReShadePreset.ini",
                "ReShade.log",
            ]);
        }
        for name in names {
            let path = child(bin, name)?;
            let rel = tx.relative(&path)?;
            if !seen.insert(key(&path)) {
                continue;
            }
            if !tx.is_dir(&path) {
                plan.observe(tx, manifest, options, &rel, None, false)?;
            }
            plan.leftovers.push((name.to_owned(), rel));
        }
        Ok(plan)
    }

    fn bind(&self, tx: &mut Transaction, options: &RestoreOptions<'_>) -> Result<()> {
        if !options.bind_originals {
            return Ok(());
        }
        let mut bound = self.bindings.clone();
        for entry in options.expected {
            if !self
                .originals
                .contains(&key(&tx.safe(text(&entry["rel"]))?))
            {
                bound.push(
                    json!({"rel":entry["rel"],"backup":entry["backup"],"sha256":entry["sha256"]}),
                );
            }
        }
        let mut added = options.added.to_vec();
        added.extend(self.added.iter().cloned());
        if !bound.is_empty() || !added.is_empty() {
            tx.record_restore_originals(&bound, &added)?;
        }
        Ok(())
    }
}

fn emit(log: &mut dyn FnMut(Value), code: &str, params: Value) {
    log(json!({"code":code,"params":params}));
}

pub fn restore_files(
    tx: &mut Transaction,
    source: &Value,
    options: &RestoreOptions<'_>,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    if source["version"] != 1 || !source["replaced"].is_array() || !source["added"].is_array() {
        return Err(invalid());
    }
    let mut manifest = wuwa::prepare_restore(tx, source, options.archived)?;
    migrate_off(&mut manifest);
    ownership::verify(tx, &manifest)?;
    optiscaler::preserve_tuned_config(tx, &mut manifest, false)?;
    if options.archived {
        let Some(residual) = archive::files(tx, &manifest, options.expected)? else {
            return Ok(json!({"directRestores":[],"sharedRestores":[],"removed":[]}));
        };
        manifest = residual;
    }
    optiscaler::shared::recover_legacy(tx, &mut manifest)?;
    let plan = Plan::prepare(tx, &manifest, options)?;
    if !options.archived {
        ownership::remove_generated_loader(tx, &manifest)?;
    }
    plan.bind(tx, options)?;
    let mut direct = Vec::new();
    let mut shared = Vec::new();
    let mut removed = Vec::new();
    for (row, entry) in rows(&manifest["replaced"]).iter().zip(&plan.bindings) {
        let rel = text(&row["rel"]);
        let file = tx.safe(rel)?;
        let name = key(&file);
        let backup = tx.safe(text(&entry["backup"]))?;
        if !tx.is_file(&backup) || entry["sha256"] != tx.digest(&backup)? {
            return Err(interrupted(format!("原始文件备份在还原期间已变化：{rel}")));
        }
        let before = plan.verify(tx, &file, rel)?;
        if plan.already.contains(&name) {
            direct.push(json!({"rel":rel,"sha256":entry["sha256"]}));
            continue;
        }
        if plan.shared.contains(&name) {
            tx.capture_guarded(&file, None)?;
            plan.verify(tx, &file, rel)?;
            if !optiscaler::shared::restore_external(tx, &manifest, row)?
                && !merge_shared(tx, &manifest, rel)?
            {
                return Err(changed(rel));
            }
            shared.push(json!(rel));
        } else {
            tx.guarded_copy(&backup, &file, before, text(&entry["sha256"]))?;
            direct.push(json!({"rel":rel,"sha256":entry["sha256"]}));
        }
        emit(
            log,
            "restored",
            json!({"rel":rel,"version":row["oldVersion"],"kind":row["kind"]}),
        );
    }
    for rel in &plan.additions {
        let file = tx.safe(rel)?;
        let before = plan.verify(tx, &file, rel)?;
        if merge_shared(tx, &manifest, rel)? {
            continue;
        }
        removed.push(json!(rel));
        if !before.is_null() {
            tx.guarded_remove(&file, before)?;
            emit(log, "deleted", json!({"rel":rel}));
        }
    }
    let mut dirs = rows(&manifest["addedDirs"]).to_vec();
    dirs.sort_by_key(|dir| std::cmp::Reverse(text(dir).len()));
    for rel in &dirs {
        if tx.remove_empty(&tx.safe(text(rel))?)? {
            emit(log, "deleted", json!({"rel":rel}));
        }
    }
    for (name, rel) in &plan.leftovers {
        let file = tx.safe(rel)?;
        if !tx.exists(&file) {
            continue;
        }
        if tx.is_dir(&file) {
            if !tx.remove_empty(&file)? {
                continue;
            }
        } else {
            let before = plan.verify(tx, &file, rel)?;
            tx.guarded_remove(&file, before)?;
            removed.push(json!(rel));
        }
        emit(log, "deleted", json!({"rel":name}));
    }
    for item in direct.iter().chain(options.expected) {
        let rel = text(&item["rel"]);
        let file = tx.safe(rel)?;
        if plan.shared.contains(&key(&file)) {
            continue;
        }
        if !tx.is_file(&file) || tx.digest(&file)? != item["sha256"] {
            return Err(interrupted(format!(
                "还原提交前目标文件缺失或内容已变化：{rel}"
            )));
        }
    }
    for value in &removed {
        let rel = text(value);
        if tx.exists(&tx.safe(rel)?) {
            return Err(interrupted(format!(
                "还原提交前应移除的文件仍然存在：{rel}"
            )));
        }
    }
    Ok(json!({"directRestores":direct,"sharedRestores":shared,"removed":removed}))
}
