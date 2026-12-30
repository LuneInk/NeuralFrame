//! Advanced graphics settings are a single transaction. Host selection, model
//! resolution and runtime checks use the same executable as the deployment.
mod consumer;
mod encore;
mod feeder;
mod graphics;
#[cfg(test)]
mod integration;
mod resources;
use super::{
    journal::{JournalError, key},
    optiscaler, preflight,
    transaction::Transaction,
    wuwa,
};
use crate::{
    hardware::enhanced,
    library::{inspection::scan_game, routes, with_game_api},
    review::rejected,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn enabled(value: &Value) -> bool {
    !matches!(text(value), "" | "off")
}

pub(crate) fn optional(route: &str) -> bool {
    super::backend::COMPONENT_ROUTES.contains(&route)
}
pub(crate) fn target_matches(root: &Path, scan: &Value, manifest: &Value) -> bool {
    if !manifest.is_object() || !scan["chosen"].is_object() {
        return false;
    }
    match manifest["game"]["exe"].as_str().filter(|s| !s.is_empty()) {
        Some(rel) => key(&root.join(rel)) == key(Path::new(text(&scan["chosen"]["path"]))),
        None => rows(&scan["exeCandidates"]).len() == 1,
    }
}
fn set_profile(manifest: &mut Value, config: &Value) {
    manifest["hardwareProfile"] = config["hardwareProfile"].clone();
    if config["resourcePreset"].is_string() {
        manifest["resourcePreset"] = config["resourcePreset"].clone();
    }
}
fn validate_stacks(config: &Value, previous: &Value) -> Result<()> {
    let (other, current) = if enabled(&config["neuralMode"]) && config.get("mfgMode").is_none() {
        ("mfg", "neural")
    } else if enabled(&config["mfgMode"]) && config.get("neuralMode").is_none() {
        ("neural", "mfg")
    } else {
        return Ok(());
    };
    let stack = &config["runtimeStack"];
    let (_, saved) = enhanced::saved_runtime_stacks(previous);
    let active = &saved[other];
    let owned = if current == "neural" {
        "neuralRendering"
    } else {
        "mfg"
    };
    if !text(stack).is_empty()
        && active.is_string()
        && active != stack
        && previous[owned]["runtimeStack"] != *stack
        && previous["route"] != "optiscaler"
    {
        return Err(rejected(
            "errSharedRuntimeStack",
            "共享运行库已更改，请在页面底部一起预览并应用。",
        ));
    }
    Ok(())
}

pub fn apply(
    tx: &mut Transaction,
    scan: &Value,
    config: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let target = &scan["chosen"];
    let exe = target["path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(Path::new)
        .ok_or_else(|| rejected("errNoExe", "未在游戏目录中找到可执行文件"))?;
    if let Some(chosen) = config["exePath"].as_str().filter(|s| !s.is_empty())
        && key(Path::new(chosen)) != key(exe)
    {
        return Err(rejected(
            "errSelectedExeMissing",
            "所选游戏程序已不在扫描列表中，请重新选择。",
        ));
    }
    tx.relative(exe)?;
    tx.deployment_gpu = config["detectedHardware"]["gpu"].clone();
    tx.observed_target_exe = Some(exe.to_path_buf());
    if !tx.preview() {
        preflight::assert_game_closed(tx.root(), Some(exe))?;
    }
    let existing = tx.active_manifest()?.unwrap_or_default();
    let same = target_matches(tx.root(), scan, &existing);
    let previous = if same { &existing } else { &Value::Null };
    let mut options = resources::resolve(scan, config, previous);
    options["gameDir"] = json!(tx.root());
    let route = text(&config["route"]);
    let protected = wuwa::game_root(tx.root(), exe);
    if config.get("performanceMonitor").is_some() || route == "hud" || optional(route) {
        return graphics::apply(tx, scan, &mut options, &existing, protected.is_some(), log);
    }
    ensure!(
        !route.is_empty() || !optional(text(&existing["route"])),
        "请在当前安装路线中修改参数。"
    );
    ensure!(
        !route.is_empty() || text(&existing["game"]["exe"]).is_empty() || same,
        "请先在安装方式中切换到所选游戏程序，再修改图形参数。"
    );
    if protected.is_some() && route == "encore" {
        return Err(rejected(
            "errEncore",
            "鸣潮继续使用独立加载路线，不切换 Encore。",
        ));
    }
    if enabled(&config["neuralMode"]) && options["nvidiaPresent"] == false {
        return Err(rejected(
            "errNeuralGpuUnsupported",
            "此安装方式需要 NVIDIA 显卡运行 DLSS 神经渲染。已检测到的显示适配器均非 NVIDIA。",
        ));
    }
    let mut result = if let Some(root) = protected {
        wuwa::configure(tx, &root, scan, &options, log)?
    } else if route == "encore" || (route.is_empty() && existing["route"] == "encore") {
        encore::apply(tx, scan, &mut options, &existing, log)?
    } else {
        validate_stacks(config, previous)?;
        classic(tx, scan, &options, &existing, previous, log)?
    };
    let current = if tx.preview() {
        scan.clone()
    } else {
        with_game_api(
            &scan_game(tx.root(), Some(exe)),
            text(&config["apiOverride"]),
        )
    };
    result["status"] = enhanced::status(tx.root(), &current, &options)?;
    Ok(result)
}

fn classic(
    tx: &mut Transaction,
    scan: &Value,
    config: &Value,
    existing: &Value,
    previous: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let target = &scan["chosen"];
    let neural = enabled(&config["neuralMode"]);
    let mfg = enabled(&config["mfgMode"]);
    let api = text(&target["api"]);
    if api.is_empty() && (neural || mfg) {
        return Err(rejected(
            "errApiChoice",
            "未识别游戏的渲染 API，请先在游戏页面选择实际使用的 API。",
        ));
    }
    let bits = target["bitness"].as_u64().unwrap_or(64);
    let label = target["apiLabel"].as_str().unwrap_or("DirectX 12");
    let legacy = bits == 32
        || matches!(api, "ddraw" | "d3d8" | "d3d9" | "d3d10" | "opengl")
        || (api == "dxgi" && label != "DirectX 12");
    let retained = matches!(text(&existing["route"]), "optiscaler" | "renodx");
    if existing["route"] == "optiscaler" && neural {
        optiscaler::assert_neural_target(tx, scan, existing)?;
    }
    let feeder =
        !retained && (existing["route"] == "feeder" || target["hasNativeDlss"] != true || legacy);
    let can_mfg = routes::supports_mfg(target);
    let mut backend = Value::Null;
    if can_mfg && mfg {
        if config["nvidiaPresent"] == false {
            return Err(rejected(
                "errMfgNvidiaRequired",
                "原生 DLSS-G 多帧生成需要 NVIDIA 显卡。",
            ));
        }
        let plan = enhanced::mfg::classic_target(target, previous, "auto", true)?;
        if !text(&plan["issue"]).is_empty() {
            return Err(rejected("errMfgInput", text(&plan["issue"])));
        }
        backend = plan["backend"].clone();
    }
    if existing["route"] == "hud" && (neural || (can_mfg && mfg)) {
        ensure!(
            previous.is_object() && previous["game"]["api"] == api,
            "请先应用所选游戏程序和渲染 API 的安装方式。"
        );
        let mut manifest = existing.clone();
        manifest["performanceMonitor"] = manifest["graphicsRoute"].take();
        manifest
            .as_object_mut()
            .unwrap()
            .shift_remove("graphicsRoute");
        manifest["route"] = json!(if neural && feeder { "feeder" } else { "native" });
        tx.save_manifest(&manifest)?;
    }
    if !can_mfg && config.get("neuralMode").is_none() && mfg {
        return Err(rejected(
            "errMfgUnsupportedApi",
            "多帧生成需要 64 位 DirectX 12 或 Vulkan 游戏。",
        ));
    }
    let opti =
        backend == "mfg-unlocker-asi" || (backend.is_null() && previous["route"] == "optiscaler");
    let mfg_route = if opti { "optiscaler" } else { "native" };
    let route = if !neural {
        mfg_route
    } else if retained {
        text(&existing["route"])
    } else if feeder {
        "feeder"
    } else {
        "native"
    };
    let request = json!({"kind":"enhanced","config":config,"route":route,"mfgRoute":mfg_route,"target":target,"scan":scan});
    let model = resources::prepare(tx, scan, config, request, neural, false)?;
    let mut nr = Value::Null;
    let mut fg = Value::Null;
    let deployed = feeder && neural;
    let feeder_summary = if deployed {
        feeder::deploy(tx, config, model.as_ref(), log)?
    } else {
        Value::Null
    };
    let mut manifest = Value::Null;
    if let Some(mode) = config.get("neuralMode") {
        let mut options = config.clone();
        options["mode"] = mode.clone();
        options["modelId"] = config["neuralModelId"].clone();
        options["expectedSha256"] = config["neuralModelSha256"].clone();
        nr = enhanced::apply_neural(tx, scan, &mut manifest, &options, log)?;
        if neural && !deployed && bits == 64 && existing["route"] != "optiscaler" {
            consumer::install(tx, scan, config, &mut manifest, log)?;
        }
    }
    if let Some(mode) = config.get("mfgMode") {
        if can_mfg || (mode == "off" && bits == 64) {
            let mut options = config.clone();
            options["mode"] = mode.clone();
            options["upgradeDlssg"] = json!(can_mfg);
            fg = enhanced::apply_mfg(tx, scan, &mut manifest, &options, log)?;
        } else {
            fg = json!({"ok":true,"mode":"off","requestedMode":mode,"multiplier":1,"skipped":mode!="off",
                "reason":(mode!="off").then(||format!("当前游戏为 {bits} 位 {label}；仅 64 位 DirectX 12 / Vulkan 路线支持原生 DLSS-G，已跳过多帧生成。"))});
        }
    }
    if (nr["preferenceOnly"] != true || config.get("mfgMode").is_some())
        && config["mfgMode"] != "off"
    {
        consumer::ensure_mfg_host(tx, &mut manifest, config)?;
    }
    let mut result = json!({"ok":true,"hardwareProfile":config["hardwareProfile"],"resourceTier":config["resourceTier"],"feederDeployed":deployed,
        "feederSummary":feeder_summary,"neuralResult":nr,"mfgResult":fg});
    if config["resourcePreset"].is_string() {
        result["resourcePreset"] = config["resourcePreset"].clone();
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selecting_another_shared_runtime_requires_both_modules() {
        let mut config =
            json!({"neuralMode":"latest_compatible","runtimeStack":"oct2026-310.9.16"});
        let previous = json!({"mfg":{"mode":"x3","runtimeStack":"baseline-310.9.1"}});
        assert!(validate_stacks(&config, &previous).is_err());
        config["mfgMode"] = json!("x3");
        assert!(validate_stacks(&config, &previous).is_ok());
    }
}
