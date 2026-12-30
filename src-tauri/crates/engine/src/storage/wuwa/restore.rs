use super::ownership::{Ownership, has_digest, legacy};
use super::resources::{addons, matches_resource, resources};
use super::*;

const MOVES: &str = "_wuwaEditedMoves";

fn move_edited(
    tx: &Transaction,
    manifest: &Value,
    result: &mut Value,
    source: &Path,
    original: &Path,
) -> Result<()> {
    let from = key(source);
    let to = key(original);
    let Some(added) = rows(&manifest["added"])
        .iter()
        .find(|v| tx.safe(text(v)).is_ok_and(|p| key(&p) == from))
    else {
        return Ok(());
    };
    let replaced = rows(&manifest["replaced"]);
    let Some(backup) = replaced
        .iter()
        .find(|v| tx.safe(text(&v["rel"])).is_ok_and(|p| key(&p) == to))
    else {
        return Ok(());
    };
    if backup["kind"] != "config"
        || !journal::valid_hash(&backup["originalSha256"])
        || replaced
            .iter()
            .any(|v| tx.safe(text(&v["rel"])).is_ok_and(|p| key(&p) == from))
    {
        return Ok(());
    }
    if tx.exists(original) || !tx.is_file(source) || tx.read(source)?.len() > 65536 {
        return Err(fail("当前配置文件已变化或过大，已停止还原并保留现场。"));
    }
    let active = tx.effective(source).context("丢失当前配置文件")?;
    if source
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(CONTROL))
    {
        read_control(&active)?;
    } else if ini::read(&active).contains('\0') {
        return Err(fail("无法读取现有的独立加载器界面设置。"));
    }
    let plan = json!({"from":from,"to":to,"added":added,"target":backup["rel"],"sha256":tx.digest(source)?});
    if !result[MOVES].is_array() {
        result[MOVES] = json!([]);
    }
    result[MOVES].as_array_mut().unwrap().push(plan);
    result["replaced"]
        .as_array_mut()
        .unwrap()
        .push(backup.clone());
    result["added"].as_array_mut().unwrap().push(added.clone());
    Ok(())
}

pub fn is_shared_config(tx: &Transaction, manifest: &Value, rel: &str) -> bool {
    tx.safe(rel)
        .is_ok_and(|p| rows(&manifest[MOVES]).iter().any(|m| m["to"] == key(&p)))
}

pub fn restore_shared_config(tx: &mut Transaction, manifest: &Value, rel: &str) -> Result<bool> {
    let name = key(&tx.safe(rel)?);
    let Some(plan) = rows(&manifest[MOVES])
        .iter()
        .find(|m| m["from"] == name || m["to"] == name)
    else {
        return Ok(false);
    };
    let source = tx.safe(text(&plan["added"]))?;
    let dest = tx.safe(text(&plan["target"]))?;
    let changed = || fail("玩家配置在还原期间已变化，已停止还原并保留现场。");
    if !has_digest(tx, &source, &plan["sha256"]) {
        return Err(changed());
    }
    if plan["from"] == name {
        if !has_digest(tx, &dest, &plan["sha256"]) {
            return Err(changed());
        }
        return Ok(false);
    }
    if tx.exists(&dest) {
        return Err(changed());
    }
    tx.guarded_copy(&source, &dest, &Value::Null, text(&plan["sha256"]))?;
    Ok(true)
}

/// Receipt-derived allowances are generated in memory. Discard any field
/// with the same name present on a user-edited disk receipt.
pub fn restore_manifest(
    tx: &Transaction,
    manifest: &Value,
    archived: bool,
    check_originals: bool,
) -> Result<Value> {
    filtered(tx, manifest, archived, check_originals, &mut HashMap::new())
}

pub(in crate::storage) fn prepare_restore(
    tx: &mut Transaction,
    manifest: &Value,
    archived: bool,
) -> Result<Value> {
    let mut outputs = HashMap::new();
    let result = filtered(tx, manifest, archived, true, &mut outputs)?;
    tx.wuwa_outputs.extend(outputs);
    Ok(result)
}

fn filtered(
    tx: &Transaction,
    manifest: &Value,
    archived: bool,
    check_originals: bool,
    outputs: &mut HashMap<String, Option<String>>,
) -> Result<Value> {
    let mut result = manifest.clone();
    result
        .as_object_mut()
        .context("errBackupInvalid")?
        .shift_remove(MOVES);
    let exe = tx.safe(text(&manifest["game"]["exe"]))?;
    let Some(root) = game_root(tx.root(), &exe) else {
        return Ok(result);
    };
    let bin = child(&root, "Client/Binaries/Win64")?;
    let owners = Ownership::inspect(tx, &bin)?;
    let links = if archived {
        Default::default()
    } else {
        legacy(tx, manifest, &bin, &owners)?
    };
    let engine_swap = manifest["rtxProxySwap"].is_object();
    let model_swap = manifest["rtxModelSwap"].is_object();
    let wuwa = manifest["route"] == "wuwa-proxy";
    let live = wuwa && !archived && check_originals;
    if live && engine_swap && links.engine.broken {
        return Err(fail("RTXManager 加载器的原始备份缺失或已变化，无法还原。"));
    }
    if live && model_swap && links.model.broken {
        return Err(fail("RTXManager 模型的原始备份缺失或已变化，无法还原。"));
    }
    let engine_pair = live
        && engine_swap
        && links.engine.linked
        && links.engine.matches
        && (!owners.engine.present || owners.engine.valid);
    let model_pair = live
        && model_swap
        && links.model.linked
        && links.model.matches
        && (!owners.model.present || owners.model.valid);
    let engine_allowed = engine_pair || (live && !engine_swap && links.control_only);
    let missing = (model_swap && !model_pair) || (engine_swap && !engine_pair);
    let loader = child(&bin, PROXY)?;
    let keep_loader = manifest["mfgLoader"].is_object()
        && !has_digest(tx, &loader, &manifest["mfgLoader"]["sha256"]);
    let engine_files = [key(&loader), key(&child(&bin, ENGINE_RECEIPT)?)];
    let model_files = [key(&child(&bin, MODEL)?), key(&child(&bin, MODEL_RECEIPT)?)];
    let choose = |value: &Value, base: &str, nested: &str| -> Result<(PathBuf, PathBuf)> {
        if value.is_string() && *value != base && *value != nested {
            return Err(JournalError::Unsafe.into());
        }
        let (a, b) = if *value == nested {
            (nested, base)
        } else {
            (base, nested)
        };
        Ok((child(&bin, a)?, child(&bin, b)?))
    };
    let (control, other_control) = choose(&manifest["mfgControlRel"], CONTROL, MOD_CONTROL)?;
    let (ui, other_ui) = choose(&manifest["mfgUiConfigRel"], UI, MOD_UI)?;
    let (c, oc, u, ou) = (key(&control), key(&other_control), key(&ui), key(&other_ui));
    let mut replaced = HashSet::new();
    for item in rows(&manifest["replaced"]) {
        replaced.insert(key(&tx.safe(text(&item["rel"]))?));
    }
    let mut tracked = replaced.clone();
    for item in rows(&manifest["added"]) {
        tracked.insert(key(&tx.safe(text(item))?));
    }
    let is_owned = |name: &str| owners.owns(name, links.tracked);
    let blocked = (owners.engine.files.contains(&c) && !engine_allowed)
        || (owners.model.files.contains(&c) && !model_pair);
    let keep_external = (manifest["rtxControlHash"].is_string()
        && (archived || !has_digest(tx, &control, &manifest["rtxControlHash"])))
        || (is_owned(&c) && (archived || blocked || !manifest["rtxControlHash"].is_string()))
        || (!archived && missing);
    let changed_control = wuwa
        && (manifest["wuwaModControlEdited"] == true
            || (!archived
                && manifest["wuwaModControlHash"].is_string()
                && tx.exists(&control)
                && !has_digest(tx, &control, &manifest["wuwaModControlHash"])));
    let keep_control = changed_control && (archived || tx.exists(&control));
    let changed_ui = wuwa
        && (manifest["wuwaModUiEdited"] == true
            || (!archived
                && (manifest["mfgUiConfigRel"] == MOD_UI
                    || manifest["wuwaModControlHash"].is_string())
                && manifest["wuwaDiagnosticsHash"].is_string()
                && tx.exists(&ui)
                && !has_digest(tx, &ui, &manifest["wuwaDiagnosticsHash"])));
    let keep_ui = changed_ui && (archived || tx.exists(&ui));
    if !archived && check_originals {
        for (edited, alternate, current, other) in [
            (keep_control, &other_control, &c, &oc),
            (keep_ui, &other_ui, &u, &ou),
        ] {
            if edited
                && tx.exists(alternate)
                && (tracked.contains(current) || tracked.contains(other))
            {
                return Err(fail(
                    "同时检测到两份被修改的配置，已停止还原以避免覆盖玩家文件。",
                ));
            }
        }
    }
    let ui_blocked = (owners.engine.files.contains(&u) && !engine_pair)
        || (!links.tracked && owners.signed.contains(&u));
    let keep_diagnostics = (manifest["wuwaDiagnosticsHash"].is_string()
        && (archived || !has_digest(tx, &ui, &manifest["wuwaDiagnosticsHash"])))
        || keep_ui
        || ui_blocked;
    let keep = |rel: &str, replacement: bool| -> Result<bool> {
        let path = tx.safe(rel)?;
        let name = key(&path);
        if !archived
            && wuwa
            && tx.exists(&path)
            && ((name == oc
                && (manifest["mfgControlRel"] == MOD_CONTROL
                    || (manifest["mfgControlRel"] == CONTROL && replaced.contains(&oc))))
                || (name == ou
                    && (manifest["mfgUiConfigRel"] == MOD_UI
                        || (manifest["mfgUiConfigRel"] == UI && replaced.contains(&ou)))))
        {
            return Ok(false);
        }
        if (keep_ui && (name == u || name == ou)) || (keep_control && (name == c || name == oc)) {
            return Ok(false);
        }
        if model_swap && model_files.contains(&name) {
            return Ok(replacement && model_pair);
        }
        if engine_swap && engine_files.contains(&name) {
            return Ok(replacement && engine_pair);
        }
        if keep_loader && name == engine_files[0] {
            return Ok(false);
        }
        if name == u {
            if keep_diagnostics {
                return Ok(false);
            }
            if !archived
                && (engine_pair || (replacement && manifest["wuwaDiagnosticsHash"].is_string()))
            {
                return Ok(true);
            }
        }
        if name == c {
            if keep_external || changed_control {
                return Ok(false);
            }
            if !archived && (engine_allowed || model_pair || (replacement && wuwa)) {
                return Ok(true);
            }
        }
        Ok(!is_owned(&name))
    };
    let mut added = vec![];
    for value in rows(&manifest["added"]) {
        if keep(text(value), false)? {
            added.push(value.clone());
        }
    }
    let mut originals = vec![];
    for row in rows(&manifest["replaced"]) {
        if keep(text(&row["rel"]), true)? {
            originals.push(row.clone());
        }
    }
    result["added"] = Value::Array(added);
    result["replaced"] = Value::Array(originals);
    if !check_originals {
        return Ok(result);
    }
    if tx.preview() && !archived {
        for (allowed, files, swap, first) in [
            (engine_pair, &engine_files, "rtxProxySwap", "proxyBefore"),
            (model_pair, &model_files, "rtxModelSwap", "modelBefore"),
        ] {
            if allowed {
                for (name, field) in files.iter().zip([first, "receiptBefore"]) {
                    if let Some(hash) = manifest[swap][field].as_str() {
                        outputs.insert(name.clone(), Some(hash.to_owned()));
                    }
                }
            }
        }
        for (allowed, name) in [
            (
                !keep_diagnostics && !keep_ui && manifest["wuwaDiagnosticsHash"].is_string(),
                &u,
            ),
            (
                !keep_external
                    && !keep_control
                    && (engine_allowed || model_pair)
                    && manifest["rtxControlHash"].is_string(),
                &c,
            ),
        ] {
            if !allowed {
                continue;
            }
            let matches = |rel: &Value| tx.safe(text(rel)).is_ok_and(|p| &key(&p) == name);
            if let Some(item) = rows(&result["replaced"])
                .iter()
                .find(|e| matches(&e["rel"]))
            {
                let path = original_path(tx.root(), manifest, text(&item["rel"]))?;
                outputs.insert(name.clone(), Some(tx.digest(&path)?));
            } else if rows(&result["added"]).iter().any(matches) {
                outputs.insert(name.clone(), None);
            }
        }
    }
    let Some(index) = resources(&root)? else {
        let allowed = addons(&bin)?;
        if !wuwa
            || rows(&result["added"])
                .iter()
                .chain(rows(&result["replaced"]).iter().map(|i| &i["rel"]))
                .any(|r| !tx.safe(text(r)).is_ok_and(|p| allowed.contains(&key(&p))))
        {
            return Err(fail(
                "当前渠道没有鸣潮官方资源清单，无法验证旧安装的运行库备份；已停止还原，保留现有文件。",
            ));
        }
        return Ok(result);
    };
    if live && !missing {
        for (eligible, source, dest) in [
            (
                keep_control && !keep_external && manifest["mfgControlRel"].is_string(),
                &control,
                &other_control,
            ),
            (
                keep_ui && !ui_blocked && manifest["mfgUiConfigRel"].is_string(),
                &ui,
                &other_ui,
            ),
        ] {
            if eligible
                && [source, dest]
                    .iter()
                    .all(|p| !index.contains_key(&key(p)) && !is_owned(&key(p)))
            {
                move_edited(tx, manifest, &mut result, source, dest)?;
            }
        }
    }
    let mut originals = Vec::new();
    for row in rows(&result["replaced"]) {
        let rel = text(&row["rel"]);
        let path = tx.safe(rel)?;
        if let Some(item) = index.get(&key(&path)) {
            if matches_resource(tx, &path, item)? {
                continue;
            }
            if !matches_resource(tx, &original_path(tx.root(), manifest, rel)?, item)? {
                return Err(fail(format!(
                    "备份与鸣潮当前版本不匹配，请先用启动器修复，再还原补丁：{rel}"
                )));
            }
        }
        originals.push(row.clone());
    }
    result["replaced"] = Value::Array(originals);
    result["added"].as_array_mut().unwrap().retain(|v| {
        tx.safe(text(v))
            .is_ok_and(|p| !index.contains_key(&key(&p)))
    });
    Ok(result)
}
