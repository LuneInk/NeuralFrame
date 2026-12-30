//! Compare a resolved game route with the current machine. Keep advisory
//! findings separate from blockers and never infer consent from missing data.
use super::{adapters::has, system::inspect_runtime};
use serde_json::{Value, json};
use std::path::Path;

fn active(mode: &Value) -> bool {
    matches!(
        mode.as_str(),
        Some("x2" | "x3" | "x4" | "x5" | "x6" | "dynamic")
    )
}
fn dlss_backend(backend: &Value) -> bool {
    matches!(
        backend.as_str(),
        Some("renodx-mfgunlock" | "mfg-unlocker-asi" | "wuwa-proxy" | "encore")
    )
}

fn context(
    kind: &str,
    route: &Value,
    exe: Option<&Path>,
    bits: &Value,
    gpu: &Value,
    dlssg: bool,
    host: bool,
) -> Value {
    let dir = exe.and_then(Path::parent);
    let opti = matches!(
        route.as_str(),
        Some("optiscaler" | "optifg" | "xemfg-optiscaler" | "anr-addon")
    );
    json!({"kind":kind,"route":route,"exeDir":dir,"helperDir":dir.map(|d|d.join("host64")),
        "bitness":bits,"requiresDlssG":dlssg,"requiresOptiScaler":host && opti,
        "requiresFeeder":host && route=="feeder","driverVersion":gpu["driver"],
        "gpuName":gpu["name"],"vramTotalMB":gpu["vramTotalMB"]})
}

fn trusted_exe(dir: &Path, path: &Value) -> std::io::Result<Option<std::path::PathBuf>> {
    let Some(file) = folder(path) else {
        return Ok(None);
    };
    let normalized;
    let relative = if file.is_absolute() {
        normalized = crate::windows_path::relative_child(dir, file).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "errUnsafeTarget")
        })?;
        normalized.as_path()
    } else {
        file
    };
    crate::storage::checked_child(dir, relative.to_str().unwrap_or_default()).map(Some)
}

pub fn status_context(dir: &Path, status: &Value) -> std::io::Result<Value> {
    let exe = trusted_exe(dir, &status["exePath"])?;
    let mfg = &status["mfg"]["currentConfig"];
    let external_xe = mfg["backend"] == "wuwa-proxy" && mfg["settings"]["xemfgStandalone"] == 1;
    let dlssg = !external_xe
        && mfg["installed"] == true
        && dlss_backend(&mfg["backend"])
        && active(&mfg["mode"]);
    Ok(context(
        "diagnostics",
        &status["installedRoute"],
        exe.as_deref(),
        &status["bitness"],
        &status["hardware"]["gpu"],
        dlssg,
        exe.is_some(),
    ))
}

/// Inspect the resolved transaction. Renderer-supplied flags never establish
/// which binaries the deployment will actually activate.
pub fn review_context(dir: &Path, info: &Value) -> std::io::Result<Option<Value>> {
    let request = &info["request"];
    let kind = string(&request["kind"]);
    let config = &request["config"];
    let state = &info["state"];
    if !matches!(
        kind,
        "install" | "enhanced" | "component-update" | "managed-batch-update"
    ) || config.get("performanceMonitor").is_some()
        || config["route"] == "hud"
        || state["settingsOnly"] == true
    {
        return Ok(None);
    }
    let target = &state["installTarget"];
    let manifest = &state["plannedManifest"];
    let route = if string(&manifest["route"]).is_empty() {
        &target["route"]
    } else {
        &manifest["route"]
    };
    let updates = matches!(kind, "component-update" | "managed-batch-update");
    let mut changes = false;
    let mut host = false;
    for row in
        info["rows"].as_array().into_iter().flatten().filter(|r| {
            r["scope"] == "game" && matches!(r["action"].as_str(), Some("add" | "replace"))
        })
    {
        changes = true;
        let name = string(&row["rel"])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default();
        host |= has!(
            name,
            r"^(?:dlss5-feed.*|optiscaler)\.(?:dll|exe|asi|addon(?:32|64))$"
        );
    }
    if updates && !host {
        return Ok(None);
    }
    let selected = if config["mfgMode"].is_null() {
        &config["encore"]["mfgMode"]
    } else {
        &config["mfgMode"]
    };
    let mfg = &manifest["mfg"];
    let dlssg = !updates
        && (kind == "install" || active(selected))
        && dlss_backend(&mfg["backend"])
        && active(&mfg["mode"]);
    if !dlssg
        && !host
        && (!changes || (selected == "off" && string(&config["neuralMode"]).is_empty()))
    {
        return Ok(None);
    }
    let game = &manifest["game"];
    let status = &info["result"]["status"];
    let path = [&game["exe"], &target["exe"], &info["inventory"]["exePath"]]
        .into_iter()
        .find(|v| !string(v).is_empty())
        .unwrap_or(&Value::Null);
    let exe = trusted_exe(dir, path)?;
    let gpu = [
        &status["hardware"]["gpu"],
        &state["deploymentGpu"],
        &target["gpu"],
    ]
    .into_iter()
    .find(|v| v.is_object())
    .unwrap_or(&Value::Null);
    let bits = [&game["bitness"], &target["bitness"], &status["bitness"]]
        .into_iter()
        .find(|v| !v.is_null())
        .unwrap_or(&Value::Null);
    Ok(Some(context(
        kind,
        route,
        exe.as_deref(),
        bits,
        gpu,
        dlssg,
        host || (kind == "install" && changes),
    )))
}

fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default().trim()
}

fn folder(value: &Value) -> Option<&Path> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(Path::new)
}

fn dlss_requirements(env: &Value, checks: &mut Vec<Value>) {
    if let Some(build @ 1..=19040) = env["build"].as_u64() {
        checks.push(json!({
            "id":"dlssg-windows-build","level":"block","feature":"DLSS-G",
            "reason":format!("当前 Windows 版本为 Build {build}，DLSS-G 帧生成需要 Windows 10 2004（Build 19041）或更高版本。")
        }));
    }
    let state = |field: &str| {
        env["hags"][field]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("unknown")
    };
    let (id, level, reason) = match (state("effective"), state("preference")) {
        ("disabled", "enabled") | ("enabled", "disabled") => (
            "mismatch",
            "warn",
            "硬件加速 GPU 计划（HAGS）的注册表偏好与当前生效状态不一致，请在系统图形设置中核实并重启电脑。",
        ),
        ("disabled", _) => (
            "disabled",
            "block",
            "当前系统已关闭硬件加速 GPU 计划（HAGS），DLSS-G 帧生成需要开启此项并重启电脑。",
        ),
        ("unknown", "disabled") => (
            "preference-disabled",
            "warn",
            "系统注册表显示硬件加速 GPU 计划（HAGS）偏好为关闭；DLSS-G 帧生成通常需要开启此项并重启电脑，请核实当前生效状态。",
        ),
        ("unknown", "enabled") => (
            "preference-only",
            "info",
            "仅读取到硬件加速 GPU 计划（HAGS）的注册表开启偏好，未能确认当前实际生效状态；若帧生成未生效请在系统图形设置中核实。",
        ),
        ("unknown", "unknown") => (
            "unknown",
            "info",
            "未能确认硬件加速 GPU 计划（HAGS）状态；若 DLSS-G 帧生成未生效，请在系统图形设置中核实。",
        ),
        _ => return,
    };
    checks.push(json!({"id":format!("dlssg-hags-{id}"),"level":level,"feature":"DLSS-G","reason":reason,"action":"scheduling"}));
}

fn vc(
    checks: &mut Vec<Value>,
    root: Option<&Path>,
    dir: Option<&Path>,
    bits: u32,
    prefix: &str,
    feature: &str,
) {
    let report = inspect_runtime(root, dir, bits, feature == "OptiScaler");
    let arch = if bits == 32 {
        "x86（32 位）"
    } else {
        "x64（64 位）"
    };
    let mut add = |code: &str, files: Vec<&str>, reason: String| {
        if files.is_empty() {
            return;
        }
        let level = if dir.is_some() && code != "unreadable" {
            "block"
        } else {
            "warn"
        };
        checks.push(
            json!({"id":format!("{prefix}-{code}"),"level":level,"feature":feature,
            "reason":reason,"action":"vcRuntime","files":files}),
        );
    };
    add(
        "wrong-bitness",
        report.wrong,
        format!("检测到与 {arch} 不匹配的 Visual C++ 运行库文件，组件将无法正常加载。"),
    );
    add(
        "missing",
        report.missing,
        format!("缺少必需的 {arch} Microsoft Visual C++ 运行库文件，请安装对应运行库后重试。"),
    );
    add(
        "unreadable",
        report.unreadable,
        format!(
            "未能确认 {arch} Visual C++ 运行库状态（系统目录不可读或缺少 SystemRoot），如启动异常请核实运行库。"
        ),
    );
}

fn driver_number(value: &str) -> Option<u32> {
    if !has!(value, r"^\d{3,4}\.\d{1,2}$") {
        return None;
    }
    let (major, minor) = value.split_once('.')?;
    Some(
        major.parse::<u32>().ok()? * 100
            + minor.parse::<u32>().ok()? * if minor.len() == 1 { 10 } else { 1 },
    )
}

fn blackwell(context: &Value, env: &Value) -> bool {
    let mut name = string(&context["gpuName"]);
    if name.is_empty() {
        let mut candidates = env["adapters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| {
                row["kind"] == "discrete" && has!(string(&row["name"]), r"\b(?:NVIDIA|RTX|GTX)\b")
            });
        let Some(row) = candidates.next() else {
            return false;
        };
        if candidates.next().is_some() {
            return false;
        }
        name = string(&row["name"]);
    }
    has!(name, r"\bRTX\s*50\d{2}\b")
        || (has!(name, r"\bRTX\s*PRO\b") && has!(name, r"\bblackwell\b"))
}

fn resolution(value: &Value) -> Option<(u64, u64)> {
    let (w, h) = if let Some(text) = value.as_str() {
        let (w, h) = text.trim().split_once(['x', 'X', '×'])?;
        let parse = |s: &str| {
            let n = s.trim();
            if !(3..=5).contains(&n.len()) || !n.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            n.parse::<u64>().ok()
        };
        (parse(w)?, parse(h)?)
    } else {
        (value["width"].as_u64()?, value["height"].as_u64()?)
    };
    ((1..100_000).contains(&w) && (1..100_000).contains(&h)).then_some((w, h))
}

pub fn evaluate(context: &Value, env: &Value, system_root: Option<&Path>) -> Vec<Value> {
    let mut checks = Vec::new();
    if !context.is_object()
        || matches!(string(&context["kind"]), "restore" | "component-rollback")
        || string(&context["route"]) == "hud"
    {
        return checks;
    }
    if context["requiresDlssG"] == true {
        dlss_requirements(env, &mut checks);
    }
    let local = folder(&context["exeDir"]);
    let opti = context["requiresOptiScaler"] == true;
    if opti {
        vc(
            &mut checks,
            system_root,
            local,
            64,
            "vc-optiscaler-x64",
            "OptiScaler",
        );
    }
    if context["requiresFeeder"] == true {
        match context["bitness"].as_u64() {
            Some(32) => {
                vc(
                    &mut checks,
                    system_root,
                    local,
                    32,
                    "vc-feeder-x86",
                    "Feeder",
                );
                let default_host = local.map(|folder| folder.join("host64"));
                let helper = folder(&context["helperDir"]).or(default_host.as_deref());
                vc(
                    &mut checks,
                    system_root,
                    helper,
                    64,
                    "vc-feeder-host64",
                    "Feeder (host64)",
                );
            }
            Some(64) => vc(
                &mut checks,
                system_root,
                local,
                64,
                "vc-feeder-x64",
                "Feeder",
            ),
            _ => (),
        }
    }
    if env["hybridGraphics"] == true {
        checks.push(json!({"id":"hybrid-graphics","level":"warn","feature":"多显卡",
            "reason":"检测到独立显卡与核显共存；如游戏未运行在独显上或加载异常，请在 Windows 图形设置中为该游戏指定高性能 GPU。",
            "action":"perApp"}));
    }
    let version = string(&context["driverVersion"]);
    if opti && driver_number(version).is_some_and(|n| n < 61_656) && blackwell(context, env) {
        checks.push(json!({"id":"driver-optiscaler-blackwell","level":"warn","feature":"OptiScaler",
            "reason":format!("当前 NVIDIA 驱动（{version}）低于 RTX 50 OptiScaler 参考基线（616.56），可按实际运行情况决定是否升级驱动。")}));
    }
    if let Some(mb) = context["vramTotalMB"]
        .as_f64()
        .filter(|&n| n > 0.0 && n <= 8192.0)
        && let Some((width, height)) = resolution(&context["resolution"])
        && width * height >= 2560 * 1440
    {
        let vram = mb.round() as u32;
        checks.push(json!({"id":"vram-high-res-low-vram","level":"warn","feature":"显存余量",
            "reason":format!("当前显示器分辨率为 {width} × {height}，显存为 {vram} MiB（不超过 8 GiB）。显示器分辨率不代表游戏实际渲染分辨率，高分辨率下开启神经渲染或帧生成可能更容易显存紧张。")}));
    }
    checks
}
