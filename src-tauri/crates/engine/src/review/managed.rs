//! Reconcile the game's saved library choices with the requested graphics
//! route. A route that owns a model must receive its precise identity, not a
//! second generic replacement pass over the route's files.
use super::*;
use crate::{
    components::{self, Library, patches::Index},
    hardware::models,
    storage::encore,
};
use anyhow::bail;

fn has_model(manifest: &Value, config: &Value, dir: &Path, profile: &Path) -> Result<bool> {
    let mut settings = config["encore"].clone();
    if settings.get("runtimeFiles").is_none() && manifest["route"] == "encore" {
        let exe = safe(dir, text(&manifest["game"]["exe"]))?;
        if text(&config["exePath"]).is_empty()
            || path_key(path(&config["exePath"])) == path_key(&exe)
        {
            if let Some(files) = manifest["encore"].get("runtimeFiles") {
                settings["runtimeFiles"] = files.clone();
            } else if config.get("neuralMode").is_none() && settings.get("neuralMode").is_none() {
                let current = encore::inspect(
                    dir,
                    &json!({"chosen":{"path":exe}}),
                    manifest,
                    Some(profile),
                );
                ensure!(
                    text(&current["error"]).is_empty(),
                    "{}",
                    text(&current["error"])
                );
                let mut merged = current["settings"].clone();
                for (k, v) in entries(&settings) {
                    merged[k] = v.clone();
                }
                settings = merged;
            }
        }
    }
    if let Some(files) = settings.get("runtimeFiles") {
        let list = rows(files);
        ensure!(
            files.is_array()
                && list.len() <= 3
                && list.iter().all(|v| matches!(text(v), "fg" | "sr" | "nr"))
                && list.iter().map(text).collect::<HashSet<_>>().len() == list.len(),
            "Encore 配套运行库选择无效。"
        );
        return Ok(list.iter().any(|v| v == "nr"));
    }
    let mode = config["neuralMode"]
        .as_str()
        .unwrap_or_else(|| text(&settings["neuralMode"]));
    Ok(!matches!(mode, "" | "off"))
}
fn only_model(selected: &Value) -> Value {
    if text(&selected["dlss-nr"]).is_empty() {
        json!({})
    } else {
        json!({"dlss-nr":selected["dlss-nr"]})
    }
}
fn omit(value: &mut Value, key: &str) {
    if let Some(fields) = value.as_object_mut() {
        fields.remove(key);
    }
}
pub fn resolve_selection(
    lib: &Library,
    dir: &Path,
    saved: &Value,
    request: &Value,
) -> Result<Value> {
    let mut clean = request.clone();
    let mut selected = saved.clone();
    let config = &request["config"];
    let manifest = Transaction::begin_restore(dir, true)?
        .active_manifest()?
        .unwrap_or_default();
    for k in ["replaceComponentModel", "expectedComponentModel"] {
        omit(&mut clean["config"], k);
    }
    if request.get("config").is_none() {
        omit(&mut clean, "config");
    }
    let route = [
        &config["route"],
        &request["requestedRoute"],
        &request["route"],
    ]
    .into_iter()
    .map(text)
    .find(|s| !s.is_empty())
    .unwrap_or("");
    let enhanced = request["kind"] == "enhanced";
    let anr = route == "anr" && config["graphics"]["neural"] == true;
    if enhanced
        && route != "encore"
        && config["neuralMode"] == "off"
        && matches!(text(&config["mfgMode"]), "" | "off")
        && (config["rememberNeuralModelOnly"] == true
            || (!text(&config["neuralModelId"]).is_empty()
                && entries(&selected).any(|(k, _)| k != "dlss-nr")
                && manifest["neuralRendering"]["mode"] == "off"))
    {
        selected = only_model(&selected);
    }
    if config.get("performanceMonitor").is_some() || route == "hud" {
        return Ok(json!({"selection":{},"request":clean}));
    }
    if matches!(
        route,
        "anr"
            | "anr-addon"
            | "sm86"
            | "sm86-delta"
            | "xemfg"
            | "xemfg-optiscaler"
            | "optifg"
            | "mfg-scene-feed"
    ) {
        if !anr {
            return Ok(json!({"selection":{},"request":clean}));
        }
        selected = only_model(&selected);
    }
    ensure!(
        route != "encore" || entries(&selected).all(|(k, _)| k == "dlss-nr"),
        "Encore 使用固定配套运行库，请先在组件与版本中清除其他组件的版本覆盖；原选择不会自动删除。"
    );
    if !enhanced {
        if route == "encore" {
            let mut options = config.clone();
            if !text(&request["exePath"]).is_empty() {
                options["exePath"] = request["exePath"].clone();
            }
            if !has_model(&manifest, &options, dir, &lib.profile)? {
                selected = json!({});
            }
        }
        return Ok(json!({"selection":selected,"request":clean}));
    }
    let pkg_id = selected.get("dlss-nr").cloned();
    omit(&mut selected, "dlss-nr");
    let mut result = json!({"selection":selected,"request":clean});
    let expected = config.get("expectedComponentModel");
    if pkg_id.is_none() && expected.is_none() {
        return Ok(result);
    }
    let uses_model = if route == "encore" {
        has_model(&manifest, config, dir, &lib.profile)?
    } else {
        anr || !matches!(text(&config["neuralMode"]), "" | "off")
    };
    let remember = route != "encore"
        && !anr
        && config["neuralMode"] == "off"
        && config["replaceComponentModel"] == true
        && !text(&config["neuralModelId"]).is_empty();
    if !uses_model && !remember {
        return Ok(result);
    }
    ensure!(
        expected.is_none() || expected == pkg_id.as_ref(),
        "此游戏的组件模型选择已改变，请刷新后重新预览。"
    );
    let Some(package_id) = pkg_id
        .as_ref()
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return Ok(result);
    };
    let requested = text(&config["neuralModelId"]);
    let requested = models::normalize(if requested.is_empty() && route == "encore" {
        text(&config["encore"]["neuralModelId"])
    } else {
        requested
    });
    let replacing = config["replaceComponentModel"] == true && !requested.is_empty();
    let package = match lib.package(package_id) {
        Ok(p) => p,
        Err(_)
            if replacing
                && !rows(&lib.catalog()?["packages"])
                    .iter()
                    .any(|p| p["id"] == package_id) =>
        {
            result["clearComponentModel"] = json!(package_id);
            return Ok(result);
        }
        Err(e) => return Err(e),
    };
    let file = rows(&package["files"])
        .iter()
        .find(|f| f["rel"] == "nvngx_dlssnr.dll")
        .filter(|_| package["component"] == "dlss-nr")
        .context("所选组件不包含神经渲染模型")?;
    let hash_mismatch = !text(&config["neuralModelSha256"]).is_empty()
        && config["neuralModelSha256"] != file["sha256"];
    if replacing {
        let known = models::catalog()
            .iter()
            .find(|m| m["sha256"] == file["sha256"]);
        let identity = json!({"id":known.map(|m|&m["id"]),"sha256":file["sha256"]});
        if !models::matches(&identity, requested) || hash_mismatch {
            result["clearComponentModel"] = json!(package_id);
            return Ok(result);
        }
    }
    if !uses_model {
        return Ok(result);
    }
    let info = models::inspect(&safe(&lib.directory(&package)?, text(&file["rel"]))?, true);
    ensure!(
        info["valid"] == true && info["sha256"] == file["sha256"],
        "组件库中的神经渲染模型已变化或缺失，请重新导入"
    );
    let matches = if requested.is_empty() {
        config["neuralMode"] != "legacy"
            || matches!(
                text(&info["knownModel"]["role"]),
                "legacy" | "legacy_blackwell" | "stock_blackwell"
            )
    } else {
        models::matches(&info, requested)
    };
    if !matches || hash_mismatch {
        let mode = if requested.is_empty() {
            text(&config["neuralMode"])
        } else {
            requested
        };
        bail!(
            "档位选择的神经模型（{mode}）与此游戏在组件库中选择的模型（{}）不同。请将两处设为同一模型，或在组件库清除此游戏的模型选择。",
            text(&info["modelId"])
        );
    }
    result["request"]["config"]["neuralModelId"] = info["modelId"].clone();
    result["request"]["config"]["neuralModelSha256"] = info["sha256"].clone();
    Ok(result)
}

impl Transaction {
    pub fn claim_classic_mfg_files(&mut self, mode: &str) -> Result<()> {
        ensure!(
            matches!(mode, "" | "off") || !self.native_only_fg,
            "此 DLSS-G 版本仅适用于游戏原生帧生成，请先在组件与版本中清除该覆盖。"
        );
        for component in ["dlss-fg", "mfg-renodx", "mfg-universal"] {
            omit(&mut self.component_remaining, component);
        }
        Ok(())
    }
    pub fn claim_graphics_model(&mut self, lib: &Library, config: &Value) -> Result<Value> {
        if text(&self.component_selection["dlss-nr"]).is_empty() {
            return Ok(config.clone());
        }
        let result = resolve_selection(
            lib,
            self.root(),
            &self.component_selection,
            &json!({"kind":"enhanced","config":config}),
        )?;
        self.component_remaining = result["selection"].clone();
        self.disable_model_source();
        Ok(result["request"]["config"].clone())
    }
}

pub fn prepare(lib: &Library, selection: &Value) -> Result<Vec<Value>> {
    let mut packages = vec![];
    let checks = Index::read(&lib.profile);
    for (component, id) in entries(selection) {
        let mut p = lib.package(text(id))?;
        let status = components::validate_replacement(component, &p, &checks)?;
        lib.verify(&p)?;
        let dir = lib.directory(&p)?;
        for file in rows(&p["files"]) {
            let rel = text(&file["rel"]);
            if binary(rel) && !rel.to_ascii_lowercase().ends_with(".exe") {
                ensure!(
                    Pe::open(&safe(&dir, rel)?)?
                        .and_then(|pe| pe.bitness(true, false))
                        .is_some(),
                    "不是有效的游戏 DLL 或插件：{rel}"
                );
            }
        }
        if status["nativeOnly"] == true {
            p["nativeOnly"] = json!(true);
        }
        if component == "dlss-fg" && p["nativeOnly"] != true {
            ensure!(
                matches!(
                    text(&p["files"][0]["version"]),
                    "310.9.0.0" | "310.9.1.0" | "310.9.16.0"
                ),
                "当前 MFG 适配层不支持这个帧生成运行库"
            );
        }
        if component == "dlss-nr" {
            let model = models::inspect(&safe(&dir, text(&p["files"][0]["rel"]))?, true);
            let devices = crate::hardware::environment();
            ensure!(
                rows(&devices["adapters"])
                    .iter()
                    .any(|g| models::compatibility(&model, text(&g["name"]))["compatible"] == true),
                "神经模型与当前 GPU 架构不匹配，或无法读取显卡信息"
            );
        }
        packages.push(p);
    }
    Ok(packages)
}

pub fn configure(tx: &mut Transaction, lib: &Library, selection: &Value) -> Result<()> {
    let mut sources = HashMap::new();
    for p in prepare(lib, selection)? {
        if p["nativeOnly"] == true {
            if p["component"] == "dlss-fg" {
                tx.native_only_fg = true;
            }
            continue;
        }
        let dir = lib.directory(&p)?;
        for file in rows(&p["files"]) {
            let rel = text(&file["rel"]);
            let Some(bits) = file["bitness"].as_u64().filter(|b| [32, 64].contains(b)) else {
                continue;
            };
            let item = (
                safe(&dir, rel)?,
                bits as u32,
                text(&file["sha256"]).to_owned(),
            );
            if p["component"] == "mfg-universal" {
                sources
                    .entry("mfgunlocker.asi".into())
                    .or_insert_with(|| item.clone());
            }
            sources.entry(rel.to_lowercase()).or_insert(item);
        }
    }
    tx.set_sources(sources);
    tx.component_selection = selection.clone();
    tx.component_remaining = selection.clone();
    Ok(())
}

pub fn patch_selection(current: &Value, changes: &Value) -> Value {
    let mut result = current.as_object().cloned().unwrap_or_default();
    for (component, id) in entries(changes) {
        result.insert(component.clone(), id.clone());
    }
    result.retain(|_, id| !text(id).is_empty());
    Value::Object(result)
}
pub fn save_choices(
    lib: &Library,
    tx: &mut Transaction,
    choices: &Value,
    expected: &Value,
    policy_patch: &Value,
) -> Result<()> {
    if tx.preview() {
        return Ok(());
    }
    let dir = tx.root().to_owned();
    let profile = lib.game_profile(&dir)?;
    for (component, _) in entries(choices) {
        ensure!(
            text(&profile["selected"][component]) == text(&expected[component]),
            "预设应用后组件版本选择已改变，请查看组件清单。"
        );
    }
    let selected = patch_selection(&profile["selected"], choices);
    let policies =
        components::merge_policies(&profile["policies"], &selected, choices, policy_patch)?;
    save_selection(lib, tx, profile, selected, policies)
}

/// A restore discards all overrides, including non-version policies. The
/// same marker as a preset switch keeps these changes invisible on rollback.
pub fn clear_choices(lib: &Library, tx: &mut Transaction) -> Result<()> {
    if tx.preview() {
        return Ok(());
    }
    let profile = lib.game_profile(tx.root())?;
    if profile["selected"] == json!({}) && profile["policies"] == json!({}) {
        return Ok(());
    }
    save_selection(lib, tx, profile, json!({}), json!({}))
}

fn save_selection(
    lib: &Library,
    tx: &mut Transaction,
    mut profile: Value,
    selected: Value,
    policies: Value,
) -> Result<()> {
    let dir = tx.root().to_owned();
    let file = lib.profile_file(&dir)?;
    if !tx.started() {
        profile["selected"] = selected;
        profile["policies"] = policies;
        return write_json(&file, &profile);
    }
    // A crash between saving the game and saving the profile must not expose
    // a selection which was rolled back. Only the UUID travels with the game.
    let folder = text(&tx.captured()["folder"]);
    let id = name(Path::new(folder)).to_owned();
    let marker = components::marker(&dir, &id)?;
    tx.write_json(&marker, &json!(id))?;
    profile["pendingPreset"] = json!({"id":id,"selected":selected,"policies":policies});
    write_json(&file, &profile)?;
    let lib = lib.clone();
    tx.after_commit(move || {
        // If settlement is interrupted the normal reader can still resolve
        // pendingPreset against the marker on the next application launch.
        if read_json(&file, Value::Null).is_ok_and(|v| v["pendingPreset"]["id"] == id)
            && let Ok(record) = lib.game_profile(&dir)
            && write_json(&file, &record).is_ok()
            && read_json(&marker, Value::Null).is_ok_and(|v| v == id)
            && fs::remove_file(&marker).is_ok()
            && let Some(parent) = marker.parent()
        {
            let _ = fs::remove_dir(parent);
        }
        Ok(())
    });
    Ok(())
}
