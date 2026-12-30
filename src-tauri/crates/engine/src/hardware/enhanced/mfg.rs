use super::{dlssg, file, ini, items, logs, string};
use crate::{
    hardware::{models::UNLOCKERS, video::architecture},
    library::{inspection::hosts, version::Version},
    pe::Pe,
    storage::{self, wuwa},
};
use anyhow::{Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{fs, path::Path, sync::LazyLock};

pub(super) const ASI: &str = r"OptiScaler\plugins\MFGUnlocker.asi";
pub(super) const ADDON: &str = "renodx-mfgunlock.addon64";
pub(super) const NO_NVIDIA: &str = "当前经典补帧路线使用 NVIDIA DLSS-G，需要 NVIDIA 显卡。";

pub fn gpu_support(options: &Value, engine: &Value) -> Value {
    gpu_with_catalog(
        options,
        engine,
        &crate::hardware::models::UNLOCKERS["asiPlugin"],
    )
}
pub(super) fn gpu_with_catalog(options: &Value, engine: &Value, legacy: &Value) -> Value {
    let name = string(&options["gpuName"]);
    let absent = options["nvidiaPresent"] == false;
    let arch = architecture(if absent { "" } else { name });
    let family = string(&arch["family"]);
    let code = string(&arch["code"]);
    let native = matches!(code, "ada" | "blackwell");
    let blackwell = code == "blackwell";
    let extension = matches!(code, "turing" | "ampere")
        && engine.is_object()
        && wuwa::matches_with_catalog(engine, file(&options["userDataDir"]), legacy);
    let default = if blackwell {
        "rtx50_desktop"
    } else if arch["isLaptop"] == true {
        "rtx40_laptop"
    } else {
        "rtx40_desktop"
    };
    let profile = if native && string(&options["hardwareProfile"]).is_empty() {
        default.into()
    } else {
        options["hardwareProfile"].clone()
    };
    let unknown = code == "unknown" && !absent;
    let unavailable = if unknown {
        json!({"status":"untested","badge":"尚未确认"})
    } else {
        json!({"status":"incompatible","badge":"不兼容"})
    };
    let x2 = if native {
        json!({"status":"untested","badge":"原生支持（需游戏验证）"})
    } else if extension {
        json!({"status":"experimental","badge":"社区支持（需游戏验证）"})
    } else {
        unavailable
    };
    let higher = if code == "ada" {
        json!({"status":"experimental","badge":"实验性支持 (需运行时验证)"})
    } else {
        x2.clone()
    };
    let summary = if blackwell {
        format!(
            "{name} (Blackwell / sm_120) 原生支持多帧生成，无需解锁。插件用于倍率与动态模式控制；实际可用倍率仍取决于游戏、驱动和运行库，需进入游戏验证。"
        )
    } else if extension {
        format!(
            "{name} ({family}) 使用已识别的 MFG-Unlocker {} 独立路线。RTX 20 / 30 的 DLSS 多帧生成属于社区扩展，需兼容的 Streamline 接入、DLSS-G 运行库和驱动；实际倍率需进入游戏验证。",
            string(&engine["version"])
        )
    } else if code == "ada" {
        format!(
            "{name} (Ada Lovelace / sm_89) 原生支持 x2 帧生成；x3/x4 使用社区组件的实验性支持，需兼容游戏和运行库。显卡能力不代表当前游戏已加载或生效。"
        )
    } else if absent {
        NO_NVIDIA.to_owned()
    } else if unknown {
        "显卡架构未识别，无法确认多帧生成能力；应用时不启用 Ada 专用修补。请先在设置中确认显卡检测结果。".to_owned()
    } else {
        format!(
            "{name} ({family}) 不具备 Ada/Blackwell 原生 DLSS-G 硬件能力。社区方案须按具体组件、游戏输入与安装路线另行判断，不能仅凭档位确认支持。"
        )
    };
    json!({"gpuName":name,"driverVersion":string(&options["driverVersion"]),"hardwareProfile":profile,
        "architecture":arch,"hardwareOpticalFlow":native,"hardwareFlipMetering":native,"nativeX2":native,
        "nativeX3X4":blackwell,"unlockRequiredForX3X4":code=="ada"||extension,
        "supportedModes":if native||extension{json!(["off","x2","x3","x4"])}else{json!(["off"])},
        "modeBadges":{"off":{"status":"verified","badge":"已验证可用"},"x2":x2,"x3":higher,"x4":higher},"summary":summary})
}

fn engine_info(path: &Path, build: &Value) -> (Option<String>, bool) {
    let recognized = fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && build["size"] == meta.len())
        && storage::sha256(path).is_ok_and(|hash| build["sha256"] == hash);
    let version = if recognized {
        build["version"].as_str().map(str::to_owned)
    } else {
        Version::open(path).number()
    };
    (version, recognized)
}

fn disabled(setting: Option<&str>) -> bool {
    setting.is_some_and(|v| v == "0" || v.eq_ignore_ascii_case("false"))
}

fn mode(enabled: bool, mult: u32) -> String {
    if enabled {
        format!("x{mult}")
    } else {
        "off".into()
    }
}
fn multiplier(value: Option<&str>) -> Option<u32> {
    value?
        .parse::<f64>()
        .ok()
        .filter(|n| matches!(n, 2.0 | 3.0 | 4.0))
        .map(|n| n as u32)
}

pub fn current(dir: &Path) -> Value {
    let mut empty =
        json!({"installed":false,"backend":null,"mode":"off","multiplier":1,"settings":{}});
    if !dir.exists() {
        return empty;
    }
    let addon = dir.join(ADDON);
    let asi = dir.join(ASI);
    if addon.exists() {
        let build = &UNLOCKERS["renodxAddon"];
        let (version, recognized) = engine_info(&addon, build);
        let config = ini::read(&dir.join("ReShade.ini"));
        let setting = |key| ini::get(&config, "RenoDX.MFGUnlock", key);
        let number = |key| {
            let value = setting(key).unwrap_or_default();
            if value.is_empty() {
                json!(0)
            } else {
                json!(value.parse::<f64>().ok())
            }
        };
        let enabled = !disabled(setting("Enabled"));
        let mult = if enabled {
            multiplier(setting("ForceMultiplier")).unwrap_or(3)
        } else {
            1
        };
        let temporal = !disabled(setting("TemporalFix"));
        let adaptive = number("AdaptiveQualityProfile");
        let strategy = if !temporal {
            "native_controls"
        } else if adaptive.as_f64() == Some(2.0) {
            "ada_desktop_ultra"
        } else {
            "ada_laptop_safe"
        };
        return json!({"installed":enabled,"backend":"renodx-mfgunlock","version":version,"recognizedBuild":recognized,
            "backendName":build["name"],"mode":mode(enabled,mult),"multiplier":mult,"mfgStrategy":strategy,
            "settings":{"enabled":enabled,"forceMultiplier":mult,"temporalFix":temporal,"qualityGuardMode":number("QualityGuardMode"),
            "runtimeSelectionMode":number("RuntimeSelectionMode"),"adaptiveQualityProfile":adaptive}});
    }
    if asi.exists() {
        let build = &UNLOCKERS["asiPlugin"];
        let (version, recognized) = engine_info(&asi, build);
        let host = ini::read(&dir.join("OptiScaler.ini"));
        let setting = |section, key| ini::get(&host, section, key);
        let mut mult = multiplier(setting("MfgUnlock", "ForceMultiplier")).unwrap_or(3);
        let mut enabled = !disabled(setting("MfgUnlock", "Enabled"));
        let mut temporal = !disabled(setting("MfgUnlock", "TemporalFix"));
        let mut control = dir.join(super::control::CONTROL);
        if !control.exists() {
            control = dir.join(super::control::MOD_CONTROL);
        }
        if let Ok(cfg) = serde_json::from_str::<Value>(&ini::read(&control)) {
            enabled = cfg["enabled"].as_bool().unwrap_or(enabled);
            temporal = cfg["temporalFix"].as_bool().unwrap_or(temporal);
            let raw = if cfg["multiplier"].is_null() {
                &cfg["forceMultiplier"]
            } else {
                &cfg["multiplier"]
            };
            let label = raw
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| raw.to_string());
            mult = multiplier(Some(&label)).unwrap_or(mult);
        }
        if let Some(count) = ["OverrideInterpolationCount", "InterpolationCount"]
            .iter()
            .find_map(|key| {
                setting("DLSSG", key)?
                    .parse::<f64>()
                    .ok()
                    .filter(|n| matches!(n, 1.0 | 2.0 | 3.0))
            })
        {
            mult = count as u32 + 1;
            enabled = true;
        }
        let frame = |key| {
            setting("FrameGen", key)
                .unwrap_or_default()
                .to_ascii_lowercase()
        };
        if disabled(setting("Plugins", "LoadAsiPlugins"))
            || disabled(setting("FrameGen", "Enabled"))
            || !matches!(frame("FGOutput").as_str(), "" | "dlssg")
            || !matches!(frame("FGNvngxReplacement").as_str(), "" | "none" | "auto")
        {
            enabled = false;
        }
        return json!({"installed":enabled,"backend":"mfg-unlocker-asi","version":version,"recognizedBuild":recognized,
            "backendName":build["name"],"mode":mode(enabled,mult),"multiplier":if enabled{mult}else{1},
            "settings":{"enabled":enabled,"forceMultiplier":mult,"temporalFix":temporal}});
    }
    empty["backendName"] = Value::Null;
    empty
}

fn asi_input(target: &Value, config: &str, input: &str) -> bool {
    let vulkan = target["api"] == "vulkan";
    if input == "dlssg" {
        return target["hasGameStreamlineFg"] == true;
    }
    if input != "upscaler" {
        return !vulkan && items(&target["classicFgInputs"]).iter().any(|v| v == input);
    }
    let kinds = if vulkan {
        items(&target["classicVkUpscalerInputs"])
    } else {
        items(&target["optiFgInputs"])
    };
    let setting = |key, value: &str| {
        ini::get(config, "Inputs", key).is_some_and(|s| s.eq_ignore_ascii_case(value))
    };
    kinds
        .iter()
        .map(string)
        .chain((vulkan && target["hasXeMfgDlssSrVk"] == true).then_some("dlss"))
        .any(|kind| {
            let keys: &[&str] = match kind {
                "dlss" => &["EnableDlssInputs"],
                "xess" => &["EnableXeSSInputs"],
                "ffx" => &["EnableFfxInputs", "UseFfxInputs"],
                "fsr2" => &["EnableFsr2Inputs", "UseFsr2Inputs"],
                "fsr3" => &["EnableFsr3Inputs", "UseFsr3Inputs"],
                _ => return false,
            };
            keys.iter().all(|k| !setting(k, "false"))
                && (kind != "fsr2"
                    || !["UseFsr2Dx11Inputs", "UseFsr2VulkanInputs"]
                        .iter()
                        .any(|k| setting(k, "true")))
        })
}

pub(super) fn private_issue(
    dir: &Path,
    config: &str,
    target: &Value,
    prepare: bool,
    tx: Option<&crate::storage::transaction::Transaction>,
) -> Result<Option<String>> {
    let exists = |path: &Path| tx.map_or_else(|| path.exists(), |tx| tx.exists(path));
    let binary = |path: &Path| match tx {
        Some(tx) => tx.effective(path).and_then(|p| Pe::open(&p).ok().flatten()),
        None => Pe::open(path).ok().flatten(),
    };
    let folder = ini::get(config, "Libraries", "OptiDllPath")
        .filter(|s| !s.eq_ignore_ascii_case("auto"))
        .unwrap_or("OptiScaler");
    let sl = std::path::absolute(dir.join(folder).join("streamline"))?;
    let child = |name: &str| -> Result<_> {
        let file = sl.join(name);
        Ok(storage::checked_child(
            dir,
            &file.strip_prefix(dir)?.to_string_lossy(),
        )?)
    };
    for name in [
        "sl.interposer.dll",
        "sl.common.dll",
        "sl.dlss_g.dll",
        "sl.reflex.dll",
        "sl.pcl.dll",
    ] {
        let symbols = if name == "sl.interposer.dll" {
            vec![
                "slInit".into(),
                "slShutdown".into(),
                "slGetFeatureFunction".into(),
            ]
        } else {
            vec!["slGetPluginFunction".into()]
        };
        if !binary(&child(name)?).is_some_and(|mut pe| {
            pe.bitness(true, false) == Some(64) && pe.has_exports(&symbols, Some(name))
        }) {
            return Ok(Some(format!(
                "OptiScaler 私有 Streamline 目录缺少有效的 64 位组件：{name}"
            )));
        }
    }
    let name = "nvngx_dlssg.dll";
    let private = child(name)?;
    let mut paths = vec![];
    if exists(&private) {
        paths.push(private);
    } else {
        paths.push(dir.join(name));
        paths.extend(
            items(&target["gameDlssgProviders"])
                .iter()
                .filter_map(file)
                .filter(|p| {
                    p.starts_with(dir)
                        && !p.components().any(|c| c == std::path::Component::ParentDir)
                })
                .map(Path::to_owned),
        );
        if let Some(root) = ini::get(config, "Libraries", "NvngxFeaturePath")
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        {
            paths.push(dir.join(root).join(name));
        }
    }
    if prepare && !paths.iter().any(|f| exists(f)) {
        return Ok(None);
    }
    let api = if target["api"] == "vulkan" {
        "VULKAN"
    } else {
        "D3D12"
    };
    let exports = ["CreateFeature", "EvaluateFeature", "ReleaseFeature"]
        .map(|s| format!("NVSDK_NGX_{api}_{s}"));
    let valid = paths.iter().any(|path| {
        binary(path).is_some_and(|mut pe| {
            let version = Version::read(&mut pe);
            pe.bitness(true, false) == Some(64)
                && version.mentions("NVIDIA")
                && version.matches_nvidia("fg")
                && pe.has_exports(&exports, Some(name))
        })
    });
    Ok((!valid).then(|| "OptiScaler 未找到可用于 DLSSG 输出的 NVIDIA nvngx_dlssg.dll。".into()))
}

pub fn classic_target(
    target: &Value,
    manifest: &Value,
    requested: &str,
    prepare: bool,
) -> Result<Value> {
    classic_target_staged(target, manifest, requested, prepare, None)
}

pub(super) fn classic_target_staged(
    target: &Value,
    manifest: &Value,
    requested: &str,
    prepare: bool,
    tx: Option<&crate::storage::transaction::Transaction>,
) -> Result<Value> {
    let exe = Path::new(string(&target["path"]));
    let dir = exe.parent().unwrap_or(Path::new(""));
    let ini = dir.join("OptiScaler.ini");
    let exists = |file: &Path| tx.map_or_else(|| file.exists(), |tx| tx.exists(file));
    let can_load = exists(&ini)
        && hosts::supports_host_staged(
            exe,
            target["api"].as_str().unwrap_or("dxgi"),
            "LoadAsiPlugins",
            tx,
        );
    let opti = manifest["route"] == "optiscaler"
        || (can_load && !exists(&dir.join("renodx-dlss5.addon64")));
    let backend = if requested != "auto" {
        requested
    } else if opti {
        "mfg-unlocker-asi"
    } else {
        "renodx-mfgunlock"
    };
    if backend == "renodx-mfgunlock" {
        return Ok(
            json!({"backend":backend,"issue":(target["hasNativeDlssFg"]!=true).then_some("当前程序未检测到可供 NVIDIA 补帧使用的 DLSS-G 输入。")}),
        );
    }
    ensure!(backend == "mfg-unlocker-asi", "无效的补帧后端");
    let issue = if !can_load {
        Some("未检测到当前程序可加载的 OptiScaler ASI 宿主。".to_owned())
    } else {
        let config = match tx {
            Some(tx) => ini::decode(&tx.read(&ini)?),
            None => ini::read(&ini),
        };
        let setting = |key, default: &str| {
            ini::get(&config, "FrameGen", key)
                .unwrap_or(default)
                .to_ascii_lowercase()
        };
        if !matches!(
            setting("FGNvngxReplacement", "auto").as_str(),
            "none" | "auto"
        ) {
            Some("OptiScaler 已选择其他 DLSSG 提供程序，请先在宿主中切回 NVIDIA 输出。".into())
        } else if setting("FGOutput", "") != "dlssg"
            || !asi_input(target, &config, &setting("FGInput", ""))
        {
            Some("当前程序缺少与 OptiScaler 配置匹配的补帧输入或 DLSSG 输出。".into())
        } else {
            private_issue(dir, &config, target, prepare, tx)
                .unwrap_or_else(|_| Some("无法检查 OptiScaler 的私有 Streamline 目录。".into()))
        }
    };
    Ok(json!({"backend":backend,"issue":issue}))
}

fn known_game(title: &str, exe: &str) -> Option<&'static Value> {
    static GAMES: LazyLock<Vec<(Regex, Value)>> = LazyLock::new(|| {
        let games: Vec<Value> =
            serde_json::from_str(include_str!("../../../../../../src/core/mfg-games.json"))
                .expect("MFG games");
        games
            .into_iter()
            .map(|mut game| {
                let regex = Regex::new(&format!("(?i){}", string(&game["pattern"])))
                    .expect("MFG title pattern");
                game["pattern"] = json!({});
                (regex, game)
            })
            .collect()
    });
    GAMES
        .iter()
        .find(|(re, _)| re.is_match(title) || re.is_match(exe))
        .map(|(_, game)| game)
}

pub fn status(root: &Path, scan: &Value, options: &Value) -> Result<Value> {
    status_with_catalog(
        root,
        scan,
        options,
        &crate::hardware::models::UNLOCKERS["asiPlugin"],
    )
}
pub(super) fn status_with_catalog(
    root: &Path,
    scan: &Value,
    options: &Value,
    legacy: &Value,
) -> Result<Value> {
    let chosen = &scan["chosen"];
    let exe = file(&chosen["path"]);
    let dir = exe.and_then(Path::parent).unwrap_or(root);
    let first = items(&scan["dlssFiles"])
        .iter()
        .find(|f| {
            string(&f["name"]).eq_ignore_ascii_case("nvngx_dlssg.dll")
                && f["bitness"] == 64
                && f["featureMismatch"] != true
        })
        .and_then(|row| file(&row["path"]));
    let adjacent = dir.join("nvngx_dlssg.dll");
    let dlssg = dlssg::inspect_dlssg_binary(if adjacent.exists() {
        &adjacent
    } else {
        first.unwrap_or(Path::new(""))
    });
    let streamline = items(&scan["streamlineFiles"])
        .iter()
        .filter(|f| chosen["bitness"] == 64 && f["bitness"] == 64 && f["featureMismatch"] != true)
        .collect::<Vec<_>>();
    let module = |name: &str| {
        streamline
            .iter()
            .find(|entry| string(&entry["name"]).eq_ignore_ascii_case(name))
            .map(|row| &row["version"])
    };
    let interposer = module("sl.interposer.dll");
    let plugin = module("sl.dlss_g.dll");
    let present = interposer.is_some() || plugin.is_some();
    let sl = json!({"present":present,"interposerVersion":interposer,"dlssgPluginVersion":plugin,
        "reflexPluginVersion":module("sl.reflex.dll"),"filesCount":streamline.len()});
    let protected = exe.and_then(|path| wuwa::game_root(root, path)).is_some();
    let proxy = if protected {
        wuwa::inspect_proxy_with_catalog(
            dir,
            &super::manifest(root)?,
            file(&options["userDataDir"]),
            legacy,
        )
    } else {
        Value::Null
    };
    let mut engine = proxy["mfg"]["engine"].clone();
    if engine.is_object() {
        engine["component"] = "mfg-universal".into();
    }
    let mut support = gpu_with_catalog(options, &engine, legacy);
    let pending = protected
        && matches!(
            string(&support["architecture"]["code"]),
            "turing" | "ampere"
        )
        && support["modeBadges"]["x2"]["status"] == "incompatible";
    if pending {
        for mode in ["x2", "x3", "x4"] {
            support["modeBadges"][mode] = json!({"status":"untested","badge":"需校验独立组件"});
        }
    }
    let config = if proxy["mfg"].is_object() {
        proxy["mfg"].clone()
    } else {
        current(dir)
    };
    let absent = options["nvidiaPresent"] == false;
    let xe = absent && proxy["mfg"]["settings"]["xemfgStandalone"] == 1;
    let mut conflicts = dlssg::conflicts(root, dir, scan, &dlssg);
    let installed = config["installed"] == true;
    let issue = if !protected && installed && chosen.is_object() {
        if config["recognizedBuild"] == true {
            classic_target(chosen, &Value::Null, string(&config["backend"]), false)?["issue"].take()
        } else {
            "当前补帧插件的文件指纹尚未识别。".into()
        }
    } else {
        Value::Null
    };
    if issue.is_string() {
        conflicts.push(
            json!({"severity":"warning","code":"MFG_CONFIGURATION_UNVERIFIED","message":issue}),
        );
    }
    let title = root.file_name().unwrap_or_default().to_string_lossy();
    let name = exe
        .and_then(Path::file_name)
        .unwrap_or_default()
        .to_string_lossy();
    let known = known_game(&title, &name);
    let (status, badge) = if conflicts.iter().any(|v| v["severity"] == "error") {
        ("incompatible", "不兼容")
    } else if pending {
        ("untested", "独立方案待校验")
    } else if support["modeBadges"]["x2"]["status"] == "incompatible" {
        (
            "incompatible",
            if xe {
                "NVIDIA DLSS-G 不可用 · 外部 XeMFG 已配置"
            } else {
                "不兼容"
            },
        )
    } else if issue.is_string() {
        ("untested", "当前补帧配置待核验")
    } else if (config["mode"] == "x2" && dlssg["valid"] == true && support["nativeX2"] == true)
        || (installed
            && config["mode"] != "off"
            && support["nativeX3X4"] == true
            && dlssg["supportsMfgX3X4"] == true)
    {
        ("verified", "文件已安装（需游戏验证）")
    } else if support["architecture"]["code"] != "unknown"
        && (installed || known.is_some() || (dlssg["valid"] == true && present))
    {
        ("experimental", "实验性支持")
    } else {
        ("untested", "尚未测试")
    };
    let effective = if xe {
        "已读取外部 XeMFG 配置，实际倍率待游戏验证".into()
    } else if absent {
        "NVIDIA DLSS-G 不可用".into()
    } else if installed {
        format!("{} (待进入游戏验证)", string(&config["mode"]))
    } else {
        "未启用 (1x)".into()
    };
    let mut report = json!({"ok":chosen.is_object(),"gameDir":root,"gameName":title,"exePath":exe,"exeDir":dir,
        "api":chosen["apiLabel"],"bitness":chosen["bitness"],"hardwareProfile":support["hardwareProfile"],
        "gpuSupport":support,"dlssg":dlssg,"streamline":sl,"currentConfig":config,"effectiveMultiplier":effective,
        "runtimeVerification":logs::mfg(root,Some(dir)),"conflicts":conflicts,"knownGame":known,"status":status,
        "statusBadge":badge,"unlockers":&*UNLOCKERS});
    if let Some(value) = scan.get("hasBackup") {
        report["hasBackup"] = value.clone();
    }
    if proxy.is_object() {
        for key in ["engine", "advanced", "version", "packageId"] {
            if let Some(v) = config.get(key) {
                report[key] = v.clone();
            }
        }
    }
    if chosen.is_object() && chosen.get("apiLabel").is_none() {
        report.as_object_mut().unwrap().remove("api");
    }
    Ok(report)
}
