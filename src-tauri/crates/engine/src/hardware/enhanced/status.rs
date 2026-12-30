//! One scan and one hardware snapshot supply the overview and its diagnostics.
use super::{
    checks::{Checks, for_target},
    file, items, mfg, neural, string,
};
use crate::{
    hardware::{PROFILES, models::CATALOG, policy},
    library::{self, foreign},
    storage::{encore, wuwa},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

fn timestamp(entry: &Value) -> i64 {
    chrono::DateTime::parse_from_rfc3339(string(&entry["updatedAt"]))
        .ok()
        .map_or(0, |d| d.timestamp_millis())
}

fn receipts(record: &Value) -> [(&'static str, &Value); 2] {
    let mut result = [
        ("neural", &record["neuralRendering"]),
        ("mfg", &record["mfg"]),
    ];
    result.sort_by_key(|(_, row)| std::cmp::Reverse(timestamp(row)));
    result
}

pub fn saved_profile(record: &Value) -> Option<&str> {
    let profile = |v: &Value| {
        v["hardwareProfile"]
            .as_str()
            .is_some_and(|s| PROFILES.get(s).is_some())
    };
    let latest = receipts(record)
        .into_iter()
        .map(|(_, v)| v)
        .find(|v| profile(v));
    if let Some(row) = latest
        && row["mode"] == "off"
        && timestamp(row) != 0
    {
        return row["hardwareProfile"].as_str();
    }
    if profile(record) {
        record["hardwareProfile"].as_str()
    } else {
        latest.and_then(|row| row["hardwareProfile"].as_str())
    }
}

pub fn saved_preset(record: &Value) -> Option<&str> {
    receipts(record)
        .into_iter()
        .find_map(|(_, row)| policy::preset(&row["resourcePreset"]))
        .or_else(|| policy::preset(&record["resourcePreset"]))
}

pub fn stacks(record: &Value) -> (Value, Value) {
    let mut fallback = None;
    let mut configured = None;
    let mut stacks = json!({});
    for (key, row) in receipts(record) {
        let stack = &row["runtimeStack"];
        if items(&CATALOG["runtimeStacks"])
            .iter()
            .any(|s| s["id"] == *stack)
        {
            fallback.get_or_insert(stack);
            if !matches!(string(&row["mode"]), "" | "off") {
                configured.get_or_insert(stack);
                stacks[key] = stack.clone();
            }
        }
    }
    (configured.or(fallback).cloned().unwrap_or_default(), stacks)
}

fn profile_info(options: &Value, gpu: &Value, manifest: &Value) -> Value {
    let saved = saved_profile(manifest);
    let mut resource = policy::resolve(
        &json!({"requestedPreset":options["resourcePreset"],"manifestPreset":saved_preset(manifest),
        "manifestProfile":saved,"gpu":gpu}),
    );
    if policy::preset(&options["resourcePreset"]).is_some() {
        resource["profileSource"] = "selected".into();
    } else {
        let inputs = json!({"requestedProfile":options["hardwareProfile"],"manifestProfile":saved,"defaultProfile":options["defaultHardwareProfile"]});
        let (id, source) = policy::select(&inputs, gpu);
        resource["profileId"] = id.into();
        resource["profileSource"] = source.into();
        if ["hardwareProfile", "defaultHardwareProfile"]
            .iter()
            .any(|&key| !string(&options[key]).is_empty())
            && let Some(tier) = policy::legacy_tier(&resource["profileId"])
        {
            resource["tier"] = tier.into();
        }
    }
    resource
}

fn multiplier(mode: &str) -> Option<u32> {
    matches!(mode, "x2" | "x3" | "x4" | "x5" | "x6").then(|| (mode.as_bytes()[1] - b'0') as u32)
}

fn dx11_host(mfg: &mut Value, exe: &Value) {
    if exe["bitness"] == 64
        && exe["apiLabel"] == "DirectX 11"
        && let Some(conflicts) = mfg["conflicts"].as_array_mut()
    {
        conflicts.retain(|c| c["code"] != "UNSUPPORTED_API_FOR_MFG");
    }
}

fn adapt_encore(nr: &mut Value, mfg: &mut Value, record: &Value, exe: &Value) {
    let enabled = record["settings"]["neuralMode"] != "off";
    let files = record["filesPresent"] == true;
    let dll = nr["dependencies"]["hasNeuralDll"] == true;
    let incompatible = enabled && dll && nr["gpuCompatibility"]["status"] == "incompatible";
    let error = !string(&record["error"]).is_empty();
    nr["mode"] = record["settings"]["neuralMode"].clone();
    nr["installed"] = (files && enabled && dll).into();
    nr["dependencies"]["hasConsumer"] = files.into();
    nr["dependencies"]["consumerAddons"] = if files {
        json!([record["proxy"]])
    } else {
        json!([])
    };
    let mut missing = vec![];
    if !files {
        missing.push("Encore 配套组件");
    }
    if enabled && !dll {
        missing.push("nvngx_dlssnr.dll");
    }
    nr["dependencies"]["missing"] = json!(missing);
    nr["overallStatus"] = if incompatible {
        "incompatible"
    } else {
        "experimental"
    }
    .into();
    nr["overallBadge"] = if error {
        "配置读取失败"
    } else if incompatible {
        "不兼容"
    } else {
        "Encore 配置已读取，运行效果待验证"
    }
    .into();
    let mode = string(&record["settings"]["mfgMode"]);
    mfg["currentConfig"] =
        json!({"installed":files,"backend":"encore","mode":mode,"multiplier":multiplier(mode)});
    dx11_host(mfg, exe);
    mfg["effectiveMultiplier"] = if mode == "off" {
        "未启用 (1x)".into()
    } else {
        Value::String(format!("{mode} (待进入游戏验证)"))
    };
    mfg["status"] = "experimental".into();
    mfg["statusBadge"] = if error {
        "配置读取失败"
    } else {
        "Encore 新增帧生成 · 待运行验证"
    }
    .into();
}

fn adapt_route(mfg: &mut Value, route: &Value, exe: &Value) {
    let kind = string(&route["route"]);
    let scene = kind == "mfg-scene-feed";
    let factor = route["multiplier"].as_u64().filter(|&n| n > 0);
    let (mode, effective) = if route["enabled"] == false {
        ("off".into(), "已关闭".into())
    } else if route["dynamic"] == true {
        ("dynamic".into(), "动态倍率，待游戏内验证".into())
    } else if matches!(kind, "xemfg-optiscaler" | "optifg") {
        ("host".into(), "由 OptiScaler 游戏内菜单控制".into())
    } else if route["driverDefault"] == true
        || (scene && route.get("multiplier") == Some(&Value::Null) && route["enabled"] == true)
    {
        (
            "follow".into(),
            if scene {
                "跟随游戏内设置（Backspace）"
            } else {
                "跟随驱动默认"
            }
            .into(),
        )
    } else if let Some(n) = factor {
        (format!("x{n}"), format!("{n}× (待进入游戏验证)"))
    } else {
        ("unknown".into(), "未知".into())
    };
    let files = route["filesPresent"] == true;
    let error = route["error"].as_str().filter(|s| !s.is_empty());
    mfg["currentConfig"] =
        json!({"installed":files,"backend":kind,"mode":mode,"multiplier":multiplier(&mode)});
    if scene && exe["api"] == "dxgi" {
        dx11_host(mfg, exe);
    }
    mfg["status"] = if files && error.is_none() {
        "experimental"
    } else {
        "untested"
    }
    .into();
    mfg["statusBadge"] = error
        .unwrap_or(if files {
            "已读取配置，待游戏内验证"
        } else {
            "配套文件尚不完整"
        })
        .into();
    mfg["effectiveMultiplier"] = effective.into();
}

fn errors(nr: &Value, mfg: &Value, early: &Value, checks: &Value) -> Vec<String> {
    let mut result = Vec::new();
    for row in items(&nr["logs"]["errors"]) {
        result.push(format!(
            "[Neural Rendering] {}: {} ({})",
            string(&row["code"]),
            string(&row["message"]),
            string(&row["file"])
        ));
    }
    for row in items(&mfg["runtimeVerification"]["errors"]) {
        result.push(format!("[MFG Manager] {}", string(row)));
    }
    if early["needed"] == true {
        let names = items(&early["addons"])
            .iter()
            .map(string)
            .collect::<Vec<_>>()
            .join(", ");
        result.push(format!(
            "[ReShade 1114] 插件 {names} 启动过晚初始化失败（error 1114），可开启提前加载修复。"
        ));
    }
    for row in items(&checks["dllConflicts"]) {
        result.push(format!(
            "[Conflict:{}] {}",
            string(&row["severity"]).to_uppercase(),
            string(&row["message"])
        ));
    }
    result
}

fn verdict(nr: &Value, mfg: &Value, route: &Value, checks: &Value) -> (&'static str, &'static str) {
    let model = route.is_null()
        || route["neural"] == true
        || (nr["installed"] == true && nr["mode"] != "off");
    if items(&checks["dllConflicts"])
        .iter()
        .any(|c| c["severity"] == "error")
        || (model && nr["overallStatus"] == "incompatible")
    {
        ("incompatible", "不兼容")
    } else if route.is_null()
        && nr["overallStatus"] == "verified"
        && (mfg["currentConfig"]["mode"] == "off" || mfg["status"] == "verified")
    {
        ("verified", "已验证可用")
    } else if nr["installed"] == true || mfg["currentConfig"]["installed"] == true {
        ("experimental", "实验性支持")
    } else {
        ("untested", "尚未测试")
    }
}

fn standalone(tier: &str, mfg: &Value, record: &Value) -> Value {
    let defaults = wuwa::neural_settings(tier);
    let current = &mfg["currentConfig"];
    let saved = if current["backend"] == "wuwa-proxy" {
        &current["settings"]
    } else {
        &Value::Null
    };
    let mut target = defaults.clone();
    for (key, value) in target.as_object_mut().into_iter().flatten() {
        if !saved[key].is_null() {
            *value = saved[key].clone();
        }
    }
    json!({"target":target,"defaults":defaults,"saved":saved,"adapterVersion":record["neuralRendering"]["profileAdapterVersion"]})
}

pub fn status(root: &Path, detected: &Value, options: &Value) -> Result<Value> {
    let mut hardware = options["detectedHardware"].clone();
    if !hardware.is_object() {
        hardware = crate::hardware::probe();
    }
    let gpu = &hardware["gpu"];
    let exe = file(&detected["chosen"]["path"]);
    let api = options["apiOverride"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| exe.map(|exe| library::api_preference(options, root, exe)))
        .unwrap_or("auto");
    let scan = library::with_game_api(detected, api);
    let chosen = &scan["chosen"];
    let record = super::manifest(root)?;
    let active = for_target(root, &scan, &record);
    let resource = profile_info(options, gpu, active);
    let profile = string(&resource["profileId"]);
    let tier = string(&resource["tier"]);
    let info = &PROFILES[profile];
    let protected = exe.and_then(|path| wuwa::game_root(root, path));
    let module_options = json!({"payloadDir":options["payloadDir"],"userDataDir":options["userDataDir"],
        "hardwareProfile":profile,"gpuName":gpu["name"],"driverVersion":gpu["driver"],"nvidiaPresent":gpu["nvidiaPresent"]});
    let mut nr = neural::status(root, &scan, &module_options)?;
    let mut fg = mfg::status(root, &scan, &module_options)?;
    let native = protected
        .as_deref()
        .map(wuwa::inspect_native_stack)
        .unwrap_or_default();
    let user_data = file(&options["userDataDir"]);
    let encore = encore::inspect(root, &scan, active, user_data);
    if encore["installed"] == true {
        adapt_encore(&mut nr, &mut fg, &encore, chosen);
    }
    let mut route = super::optional::inspect(root, active, user_data)?;
    if route["route"] == "hud" || !neural::target_matches(root, exe, &route["exePath"]) {
        route = Value::Null;
    }
    if route.is_object() {
        adapt_route(&mut fg, &route, chosen);
    }
    let mut checks = Checks {
        scan: &scan,
        neural: &nr,
        mfg: &fg,
        hardware: &hardware,
        profile,
        tier: Some(tier),
        protected: protected.is_some(),
    }
    .evaluate(root, &record)?;
    if protected.is_some() && native["indexMissing"] == true {
        checks["dlssCompat"]["summary"]="当前渠道未提供官服资源清单，使用独立加载保护：仅管理主程序旁的补丁文件，不替换游戏原有 DLSS / Streamline。".into();
    }
    let unknown = |message: &str| json!({"hardwareProfile":profile,"level":"unknown","vramTotalMB":gpu["vramTotalMB"].as_f64().filter(|&n|n!=0.0),"summary":message});
    if encore["installed"] == true {
        checks["dlssCompat"]["summary"] =
            "Encore 使用独立加载器与配套运行库新增帧生成；配置读取不代表已在游戏中生效。".into();
        checks["slChainCheck"] = json!({"ok":encore["filesPresent"]==true,"message":"Encore 配套运行库已登记；请在运行诊断与游戏内面板核对执行状态。"});
        checks["motionVectorCheck"]["configurationSupported"] = false.into();
        checks["motionVectorCheck"]["message"] =
            "Encore 使用自身的运动估计设置，不读取 RenoDX 的边界保护参数。".into();
        checks["hudFlickerCheck"]["configurationSupported"] = false.into();
        checks["hudFlickerCheck"]["message"] =
            "Encore 使用自身的 HUD 处理设置，不读取 RenoDX QualityGuard。".into();
        checks["vramBudget"] = unknown("Encore 尚无显存预算模型，请以游戏中的实际占用为准。");
    }
    if route.is_object() {
        checks["dlssCompat"]["summary"] = fg["statusBadge"].clone();
        checks["slChainCheck"] = json!({"ok":route["filesPresent"],"message":fg["statusBadge"]});
        checks["vramBudget"] = unknown("此后端未建立显存预算模型，请在游戏内读取实际占用。");
    }
    let foreign = foreign::inspect(
        root,
        &scan,
        active.is_object() || checks["backupCheck"]["hasManifest"] == true,
    );
    let early = foreign::early_load(root, &scan, active);
    let logs = errors(&nr, &fg, &early, &checks);
    let (status, badge) = verdict(&nr, &fg, &route, &checks);
    let (stack, stacks) = stacks(active);
    let default_stack = policy::evaluate(
        "runtimeStack",
        &json!({"gpu":gpu,"fallbackProfile":string(&gpu["name"]).is_empty().then_some(profile)}),
    );
    let game = root.file_name().unwrap_or_default().to_string_lossy();
    let api = if chosen.is_object() {
        &chosen["apiLabel"]
    } else {
        &json!("Unknown")
    };
    let installed_route = active
        .is_object()
        .then(|| {
            scan["install"]["route"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| active["route"].as_str().filter(|s| !s.is_empty()))
        })
        .flatten();
    let standalone = protected.is_some().then(|| standalone(tier, &fg, active));
    hardware["activeProfile"] = profile.into();
    hardware["activeProfileInfo"] = info.clone();
    let diagnostics = json!({"gameName":game,"graphicsApi":api,"hardwareProfile":profile,"hardwareProfileLabel":info["label"],
        "resourcePreset":resource["preset"],"resourceTier":tier,"resourceLabel":if tier=="full"{"100% 原生满血"}else{"75% 省显存"},
        "neuralStatus":nr["overallBadge"],"mfgStatus":fg["statusBadge"],"dllConflicts":checks["dllConflicts"],
        "errorLogs":logs,"foreignInstalls":foreign,"reshadeEarlyLoad":early,"backupStatus":checks["backupCheck"]["badge"],
        "coExecution":checks,"combinedStatus":status,"combinedBadge":badge});
    Ok(
        json!({"ok":chosen.is_object(),"gameName":game,"gameDir":root,"exePath":chosen["path"],"graphicsApi":api,
        "bitness":chosen["bitness"],"installedRoute":installed_route,"hardwareProfile":profile,
        "hardwareProfileSource":resource["profileSource"],"hardwareProfileInfo":info,"resourcePreset":resource["preset"],
        "resourceTier":tier,"autoResourceTier":resource["autoTier"],"defaultRuntimeStack":default_stack,
        "configuredRuntimeStack":stack,"configuredRuntimeStacks":stacks,"launcherProtected":protected.is_some(),
        "nativeRuntimeStack":native,"encore":encore,"graphicsRoute":route,"standaloneProfile":standalone,
        "hardwareProfiles":&*PROFILES,"hardware":hardware,"neural":nr,"mfg":fg,"diagnostics":diagnostics}),
    )
}
