//! A component revision can exchange existing files but cannot enable a new
//! feature. Each revision keeps its own bytes separate from the permanent
//! first-install backup that backs "Restore originals".
use super::managed::{patch_selection, prepare, save_choices};
use super::*;
use crate::{
    components::{Library, definitions},
    hardware::models,
    library::compatibility,
    storage::preflight,
};
use anyhow::bail;
use regex::Regex;
use std::sync::LazyLock;
use uuid::Uuid;

const CHANGED: &str = "游戏组件已被其他操作更改，请重新预览";
const EXE_CHANGED: &str = "游戏主程序已变化，请重新预览";
const INVALID_REVISION: &str = "上一版组件快照损坏或缺失";
const STALE: &str = "回滚记录已变化，请刷新列表";

fn entry_for<'a>(package: &'a Value, file: &Path) -> Option<&'a Value> {
    let n = name(file);
    rows(&package["files"]).iter().find(|f| {
        text(&f["rel"]).eq_ignore_ascii_case(n)
            || (package["component"] == "mfg-universal"
                && n.eq_ignore_ascii_case("mfgunlocker.asi"))
    })
}
fn fingerprint(manifest: &mut Value, rel: &str, old: &str, new: &str) {
    if manifest["mfg"]["files"][rel]["installed"] == old {
        manifest["mfg"]["files"][rel]["installed"] = json!(new);
    }
}
fn version(tx: &Transaction, file: &Path) -> Option<String> {
    tx.effective(file).and_then(|p| Version::open(&p).number())
}
fn bits(tx: &Transaction, file: &Path, dll: bool) -> Option<u32> {
    tx.effective(file)
        .and_then(|p| Pe::open(&p).ok().flatten())
        .and_then(|pe| pe.bitness(dll, false))
}
fn parse_version(value: &str) -> Option<[u64; 4]> {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([0-9]+)\.([0-9]+)\.([0-9]+)(?:\.([0-9]+))?").unwrap());
    let captures = PATTERN.captures(value)?;
    Some(std::array::from_fn(|i| {
        captures
            .get(i + 1)
            .and_then(|s| s.as_str().parse().ok())
            .unwrap_or(0)
    }))
}
pub fn newer(a: &str, b: &str) -> bool {
    parse_version(a)
        .zip(parse_version(b))
        .is_some_and(|(next, installed)| next > installed)
}
fn sync_model(
    tx: &Transaction,
    manifest: &mut Value,
    paths: impl IntoIterator<Item = PathBuf>,
) -> Result<bool> {
    if !manifest["neuralRendering"].is_object() || manifest["neuralRendering"]["mode"] == "off" {
        return Ok(false);
    }
    let models: Vec<_> = paths
        .into_iter()
        .filter(|p| name(p).eq_ignore_ascii_case("nvngx_dlssnr.dll"))
        .collect();
    if models.is_empty() {
        return Ok(false);
    }
    let exe = tx.safe(text(&manifest["game"]["exe"]))?;
    let bin = exe.parent().context(EXE_CHANGED)?;
    let mut candidates = vec![];
    if bits(tx, &exe, false) == Some(32) {
        candidates.push(bin.join("host64/nvngx_dlssnr.dll"));
    }
    candidates.push(bin.join("nvngx_dlssnr.dll"));
    candidates.extend(models);
    let mut info = Value::Null;
    for file in candidates {
        tx.relative(&file)?;
        if let Some(actual) = tx.effective(&file) {
            info = models::inspect(&actual, true);
            break;
        }
    }
    let valid = info["valid"] == true;
    let update = json!({"modelId":if valid{&info["modelId"]}else{&Value::Null},
        "modelVersion":if valid{&info["version"]}else{&Value::Null},"sha256":info["sha256"],
        "architectures":rows(&info["architectures"])});
    let changed = entries(&update).any(|(k, v)| manifest["neuralRendering"].get(k) != Some(v));
    if changed {
        for (k, v) in entries(&update) {
            manifest["neuralRendering"][k] = v.clone();
        }
    }
    Ok(changed)
}
struct Target<'a> {
    path: PathBuf,
    pkg: &'a Value,
    member: &'a Value,
    before: String,
    source: PathBuf,
    replace: bool,
}
fn targets<'a>(
    lib: &Library,
    tx: &Transaction,
    scan: &Value,
    manifest: &Value,
    packages: &'a [Value],
    strict: bool,
    upgrade_only: bool,
) -> Result<Vec<Target<'a>>> {
    let files = candidate_files(tx, scan, manifest, |n| {
        packages
            .iter()
            .any(|p| entry_for(p, Path::new(n)).is_some())
    })?;
    let root = wuwa::game_root(tx.root(), path(&scan["chosen"]["path"]));
    let protected = wuwa::protected_component_files(root.as_deref());
    let pins = route_hashes(manifest);
    let native = native_targets(scan, manifest);
    let mut invalid = HashSet::new();
    let mut fixed = HashSet::new();
    let mut guarded = HashSet::new();
    let mut found = vec![];
    for file in files {
        if !tx.is_file(&file) {
            continue;
        }
        for pkg in packages {
            let Some(f) = entry_for(pkg, &file) else {
                continue;
            };
            if !bits(tx, &file, true).is_some_and(|b| f["bitness"] == b) {
                continue;
            }
            let id = text(&pkg["id"]);
            if protected(&file) {
                guarded.insert(id);
            } else if pins.contains_key(&key(&tx.relative(&file)?)) {
                fixed.insert(id);
            } else if super::inventory::feature(&file).is_some_and(|feature| {
                tx.effective(&file)
                    .is_none_or(|source| !Version::open(&source).matches_nvidia(feature))
            }) {
                invalid.insert(id);
            } else if pkg["nativeOnly"] == true && !native.contains(&path_key(&file)) {
                fixed.insert(id);
            } else {
                let before = tx.digest(&file)?;
                let replace = f["sha256"] != before
                    && (!upgrade_only
                        || newer(
                            text(&f["version"]),
                            version(tx, &file).as_deref().unwrap_or_default(),
                        ));
                found.push(Target {
                    path: file.clone(),
                    pkg,
                    member: f,
                    before,
                    replace,
                    source: safe(&lib.directory(pkg)?, text(&f["rel"]))?,
                });
            }
        }
    }
    if strict {
        let missing: Vec<_> = packages
            .iter()
            .filter(|p| !found.iter().any(|r| r.pkg["id"] == p["id"]))
            .collect();
        for (group, message) in [
            (&guarded, "当前组件受游戏启动器保护，请通过游戏页管理。"),
            (&fixed, "此运行库由已安装路线管理，请在游戏页修改。"),
            (&invalid, "已检测到同名文件，但组件身份不匹配。"),
        ] {
            ensure!(
                !missing.iter().any(|p| group.contains(text(&p["id"]))),
                message
            );
        }
        if !missing.is_empty() {
            bail!(
                "请先通过安装路线启用这些组件，再独立更新：{}",
                missing
                    .iter()
                    .map(|p| text(&p["component"]))
                    .collect::<Vec<_>>()
                    .join("、")
            );
        }
    }
    Ok(found)
}

fn prior(selection: &Value, involved: &HashSet<&str>) -> Value {
    Value::Object(
        entries(selection)
            .filter(|(k, _)| involved.contains(k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    )
}
fn history(manifest: &Value) -> Value {
    json!({"date":manifest["date"],"game":manifest["game"],"route":"component-library","replaced":[]})
}
fn verify_inputs(
    tx: &Transaction,
    observed: &[Target<'_>],
    exe: &Path,
    before: &deployment::Stamp,
    manifest: &Value,
    upgrade_only: bool,
) -> Result<()> {
    for row in observed {
        ensure!(
            tx.is_file(&row.path) && tx.digest(&row.path)? == row.before,
            CHANGED
        );
        if row.replace {
            ensure!(
                row.source.is_file() && storage::sha256(&row.source)? == row.member["sha256"],
                "组件文件已变化或缺失，请重新下载：{}",
                name(&row.source)
            );
        }
    }
    ensure!(
        deployment::stamp(exe).as_ref().ok() == Some(before),
        EXE_CHANGED
    );
    ensure!(
        tx.active_manifest()?.as_ref().unwrap_or(&Value::Null) == manifest,
        "组件安装记录已变化，请重新预览"
    );
    if upgrade_only && compatibility::has_anti_cheat(tx.root(), Some(exe)) {
        return Err(rejected(
            "errBatchAntiCheat",
            "检测到反作弊组件，请在单游戏页单独确认。",
        ));
    }
    Ok(())
}
pub fn apply(
    lib: &Library,
    tx: &mut Transaction,
    selection: &Value,
    options: &Value,
) -> Result<Value> {
    let packages = prepare(lib, selection)?;
    let existing = tx.active_manifest()?.unwrap_or_default();
    let previous = existing["game"]["exe"]
        .as_str()
        .map(|rel| tx.safe(rel))
        .transpose()?;
    let scan = inspection::scan_game(tx.root(), previous.as_deref());
    let exe = scan["chosen"]["path"]
        .as_str()
        .map(Path::new)
        .context("未找到游戏主程序")?;
    ensure!(
        previous
            .as_ref()
            .is_none_or(|p| path_key(p) == path_key(exe)),
        "原安装的游戏主程序已变化，请重新选择安装目标。"
    );
    let upgrade = options["upgradeOnly"] == true;
    let observed = targets(
        lib,
        tx,
        &scan,
        &existing,
        &packages,
        options["strict"] == true,
        upgrade,
    )?;
    let before = deployment::stamp(exe)?;
    let changed: Vec<_> = observed.iter().filter(|r| r.replace).collect();
    let mut manifest = existing.clone();
    if changed.is_empty() {
        if !upgrade
            && existing.is_object()
            && sync_model(tx, &mut manifest, observed.iter().map(|r| r.path.clone()))?
        {
            preflight::assert_game_closed(tx.root(), Some(exe))?;
            verify_inputs(tx, &observed, exe, &before, &existing, upgrade)?;
            tx.save_manifest(&manifest)?;
        }
        return Ok(json!({"ok":true,"changed":0,"message":"已安装文件与所选版本一致。"}));
    }
    preflight::assert_game_closed(tx.root(), Some(exe))?;
    verify_inputs(tx, &observed, exe, &before, &existing, upgrade)?;
    if !manifest.is_object() {
        manifest =
            tx.begin_manifest(exe, scan["chosen"]["api"].as_str().unwrap_or("dxgi"), true)?;
        manifest["componentOnlySince"] = manifest["date"].clone();
    }
    let mut log = history(&manifest);
    let preset = &options["preset"];
    let empty = json!({});
    let profile = options.get("profileChoices").unwrap_or(&empty);
    let choices = preset.get("choices").unwrap_or(profile);
    let involved: HashSet<_> = changed
        .iter()
        .map(|r| text(&r.pkg["component"]))
        .chain(entries(choices).map(|(k, _)| k.as_str()))
        .collect();
    let current = &manifest["componentSelection"];
    let prior_selection = options
        .get("previousSelection")
        .filter(|v| !v.is_null())
        .unwrap_or(current);
    let id = Uuid::new_v4().to_string();
    let mut revision = json!({"id":id,"at":now(),"files":[],"profileChoices":profile,
        "previousSelection":prior(prior_selection,&involved),"previousInstalledSelection":prior(current,&involved)});
    if preset.is_object() {
        revision["preset"] = preset.clone();
    }
    let mut patch = json!({});
    for (i, row) in changed.iter().enumerate() {
        let rel = tx.relative(&row.path)?;
        let snapshot = format!("_DLSS5_Backup/component-revisions/{id}/{i}.bin");
        let saved = tx.safe(&snapshot)?;
        tx.copy(&row.path, &saved)?;
        let before = tx.digest(&saved)?;
        ensure!(before == row.before, CHANGED);
        let after = text(&row.member["sha256"]);
        let component = text(&row.pkg["component"]);
        revision["files"].as_array_mut().unwrap().push(json!({"rel":rel,"snapshot":snapshot,"sha256":before,"after":after,"component":component}));
        log["replaced"].as_array_mut().unwrap().push(json!({"rel":rel,"oldVersion":version(tx,&saved),"newVersion":row.member["version"],"beforeHash":before,"afterHash":after}));
        tx.copy_tracked(&mut manifest,&row.source,&row.path,&json!({"kind":"component-library","newVersion":row.member["version"],"fixedSource":true}))?;
        if tx.digest(&row.path).as_deref().ok() != Some(after) {
            let kind = if tx.is_file(&row.path) {
                "changed"
            } else {
                "missing"
            };
            return Err(Failure(super::confirm::verification_error(
                vec![json!({"rel":rel,"phase":"beforeCommit","kind":kind})],
                false,
            ))
            .into());
        }
        fingerprint(&mut manifest, &rel, &before, after);
        patch[component] = row.pkg["id"].clone();
    }
    sync_model(tx, &mut manifest, changed.iter().map(|r| r.path.clone()))?;
    let mut revisions = rows(&manifest["componentHistory"]).to_vec();
    revisions.push(revision);
    manifest["componentHistory"] = json!(revisions);
    for (k, v) in entries(choices) {
        patch[k] = v.clone();
    }
    manifest["componentSelection"] = patch_selection(&manifest["componentSelection"], &patch);
    tx.save_manifest(&manifest)?;
    Ok(json!({"ok":true,"changed":changed.len(),"restartRequired":true,"historyManifest":log}))
}

fn undo(current: &Value, previous: &Value, choices: &Value, preset: bool) -> Result<Value> {
    let mut restore = json!({});
    for (component, expected) in entries(choices) {
        if text(&current[component]) != expected
            && (preset || current.get(component) != previous.get(component))
        {
            bail!(if preset {
                "预设应用后组件版本选择已改变，请查看组件清单。"
            } else {
                "组件更新后版本选择已改变，请查看组件清单。"
            });
        }
        restore[component] = json!(text(&previous[component]));
    }
    Ok(patch_selection(current, &restore))
}
pub fn rollback(lib: &Library, tx: &mut Transaction, snapshot_id: &str) -> Result<Value> {
    let mut manifest = tx.active_manifest()?.context(STALE)?;
    let revision = rows(&manifest["componentHistory"])
        .last()
        .filter(|v| v["id"] == snapshot_id)
        .cloned()
        .context(STALE)?;
    ensure!(
        Uuid::parse_str(snapshot_id).is_ok_and(|v| v.to_string().eq_ignore_ascii_case(snapshot_id))
            && !rows(&revision["files"]).is_empty(),
        INVALID_REVISION
    );
    let dir = tx.root().to_owned();
    let folder = format!("_DLSS5_Backup/component-revisions/{snapshot_id}");
    let exe = tx.safe(text(&manifest["game"]["exe"]))?;
    let stamp = deployment::stamp(&exe)?;
    preflight::assert_game_closed(&dir, Some(&exe))?;
    let mut involved = HashSet::new();
    for f in rows(&revision["files"]) {
        let component = text(&f["component"]);
        if definitions().get(component).is_some() {
            involved.insert(component);
        } else if let Some(rel) = f["rel"].as_str() {
            let filename = name(Path::new(rel)).to_ascii_lowercase();
            if matches!(filename.as_str(), "rtxmfg.dll" | "mfgunlocker.asi") {
                involved.insert("mfg-universal");
            }
            for (id, def) in entries(definitions()) {
                if rows(&def["files"])
                    .iter()
                    .any(|v| text(v).eq_ignore_ascii_case(&filename))
                {
                    involved.insert(id.as_str());
                }
            }
        }
    }
    let profile = lib.game_profile(&dir)?;
    let current = &profile["selected"];
    let installed = &manifest["componentSelection"];
    let preset = revision["preset"].is_object();
    let choices = revision["preset"]
        .get("choices")
        .or_else(|| revision.get("profileChoices"))
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| {
            let mut changes = json!({});
            for id in &involved {
                if !text(&current[*id]).is_empty() && current[*id] == installed[*id] {
                    changes[*id] = current[*id].clone();
                }
            }
            changes
        });
    let profile_selection = undo(current, &revision["previousSelection"], &choices, preset)?;
    let mut restored = json!({});
    for (id, _) in entries(&choices) {
        if current.get(id) != profile_selection.get(id) {
            restored[id] = json!(text(&profile_selection[id]));
        }
    }
    if entries(&restored).next().is_some() {
        lib.validate_selection(&restored)?;
    }
    let previous = revision
        .get("previousInstalledSelection")
        .filter(|v| !v.is_null())
        .unwrap_or(&revision["previousSelection"]);
    let selection = if preset {
        undo(installed, previous, &choices, true)?
    } else {
        let mut patch = json!({});
        for id in involved
            .into_iter()
            .chain(entries(&choices).map(|(k, _)| k.as_str()))
        {
            patch[id] = json!(text(&previous[id]));
        }
        patch_selection(installed, &patch)
    };
    let mut files = vec![];
    let mut unique = HashSet::new();
    for (i, f) in rows(&revision["files"]).iter().enumerate() {
        ensure!(
            f["snapshot"] == format!("{folder}/{i}.bin"),
            INVALID_REVISION
        );
        let saved = tx.safe(text(&f["snapshot"]))?;
        let rel = text(&f["rel"]);
        ensure!(
            !key(rel).starts_with("_dlss5_backup\\") && unique.insert(key(rel)),
            INVALID_REVISION
        );
        let target = tx.safe(rel)?;
        ensure!(
            tx.is_file(&saved) && tx.digest(&saved)? == f["sha256"],
            INVALID_REVISION
        );
        ensure!(
            tx.is_file(&target) && tx.digest(&target)? == f["after"],
            "游戏组件已被其他操作更改，不能覆盖；请先查看组件清单"
        );
        files.push((f, saved, target));
    }
    ensure!(
        deployment::stamp(&exe).as_ref().ok() == Some(&stamp),
        EXE_CHANGED
    );
    ensure!(tx.active_manifest()?.as_ref() == Some(&manifest), STALE);
    let mut log = history(&manifest);
    for (f, saved, target) in &files {
        let old_version = version(tx, target);
        let new_version = version(tx, saved);
        log["replaced"].as_array_mut().unwrap().push(json!({"rel":f["rel"],"oldVersion":old_version,"newVersion":new_version,"beforeHash":f["after"],"afterHash":f["sha256"]}));
        tx.assert_file_state(target, &f["after"])?;
        tx.copy_tracked(
            &mut manifest,
            saved,
            target,
            &json!({"kind":"component-rollback","newVersion":new_version}),
        )?;
        ensure!(
            tx.digest(target)? == f["sha256"],
            "复制期间回滚快照发生变化，已停止回滚"
        );
        fingerprint(
            &mut manifest,
            text(&f["rel"]),
            text(&f["after"]),
            text(&f["sha256"]),
        );
        tx.remove(saved)?;
    }
    sync_model(tx, &mut manifest, files.iter().map(|(_, _, p)| p.clone()))?;
    manifest["componentHistory"]
        .as_array_mut()
        .context(INVALID_REVISION)?
        .pop();
    manifest["componentSelection"] = selection;
    tx.save_manifest(&manifest)?;
    if !tx.preview() && entries(&restored).next().is_some() {
        let mut preserved = json!({});
        for (id, _) in entries(&restored) {
            let policy = &profile["policies"][id];
            if !policy.is_null()
                && (policy["mode"] != "pinned" || policy["packageId"] != current[id])
            {
                preserved[id] = policy.clone();
            }
        }
        save_choices(lib, tx, &restored, &choices, &preserved)?;
    }
    let _ = tx.remove_empty(&tx.safe(&folder)?);
    let mut result = json!({"ok":true,"changed":files.len(),"selection":profile_selection,"restartRequired":true,"historyManifest":log});
    if preset {
        result["presetRollback"] = json!(true);
    }
    Ok(result)
}
