use super::{file, ini, items, logs, relative, string};
use crate::{
    hardware::{
        PROFILES,
        models::{self, CATALOG},
    },
    library::version::Version,
    pe::Pe,
    scan::find_markers,
    storage::transaction::MANIFEST,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) const MODEL: &str = "nvngx_dlssnr.dll";
const SR: &str = "nvngx_dlss.dll";
pub(super) const RENDERERS: [&str; 2] = ["renodx-dlss5.addon64", "renodx-dlss.addon64"];

pub fn has_addon(dir: &Path, name: &str) -> bool {
    Pe::open(&dir.join(name))
        .ok()
        .flatten()
        .is_some_and(|mut pe| {
            let bits = if name.ends_with("32") { 32 } else { 64 };
            pe.bitness(true, false) == Some(bits)
                && pe.has_exports(&["NAME".into(), "DESCRIPTION".into()], Some(name))
        })
}

pub(super) fn model_paths(scan: &Value, exe: &Path, target: &Path) -> Vec<PathBuf> {
    let mut paths = vec![target.join(MODEL)];
    if exe != target {
        paths.push(exe.join(MODEL));
    }
    for entry in items(&scan["dlssFiles"]) {
        if string(&entry["name"]).eq_ignore_ascii_case(MODEL)
            && let Some(path) = file(&entry["path"])
            && !paths.iter().any(|p| p == path)
        {
            paths.push(path.to_owned());
        }
    }
    paths
}

fn valid_sr(path: &Path) -> bool {
    Pe::open(path).ok().flatten().is_some_and(|mut pe| {
        pe.bitness(true, false) == Some(64) && Version::read(&mut pe).matches_nvidia("sr")
    })
}

fn bridge(target: &Path) -> bool {
    let host = target.join("dlss5-feed-host64.exe");
    Pe::open(&host)
        .ok()
        .flatten()
        .is_some_and(|pe| pe.bitness(false, true) == Some(64))
        && find_markers(
            &host,
            &["dlss5-feed-host.log".into(), r"pipe\dlss5-feed.".into()],
        )
        .is_ok_and(|markers| markers.len() == 2)
}

pub(super) fn target_matches(root: &Path, exe: Option<&Path>, record: &Value) -> bool {
    if let (Some(exe), Some(path)) = (exe, file(record)) {
        crate::windows_path::key(&root.join(path)) == crate::windows_path::key(exe)
    } else {
        false
    }
}

fn saved(root: &Path, exe: Option<&Path>, scan: &Value) -> Value {
    let mut manifest = fs::read(root.join(MANIFEST))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .unwrap_or_default();
    let path = &manifest["game"]["exe"];
    if (file(path).is_some() && target_matches(root, exe, path))
        || (file(path).is_none()
            && items(&scan["exeCandidates"]).len() == 1
            && manifest.is_object())
    {
        manifest["neuralRendering"].take()
    } else {
        Value::Null
    }
}

fn remembered(nr: &Value, available: &[Value], active: &Value) -> Value {
    if nr["mode"] != "off" {
        return Value::Null;
    }
    let Some(id) = [&nr["rememberedModelId"], &nr["modelId"]]
        .into_iter()
        .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
        .map(models::normalize)
    else {
        return Value::Null;
    };
    if id.starts_with("custom-") {
        if let Some(known) = available.iter().find(|m| models::matches(m, id)) {
            return known["id"].clone();
        }
        if active["valid"] == true && models::matches(active, id) {
            return active["modelId"].clone();
        }
    }
    id.into()
}

fn current(root: &Path, available: &[Value], active: &Value) -> Value {
    if active["valid"] != true {
        return Value::Null;
    }
    let path = file(&active["filePath"]).expect("verified model path");
    let name = available
        .iter()
        .find(|m| m["sha256"] == active["sha256"])
        .map_or(&active["modelName"], |m| &m["name"]);
    json!({"id":active["modelId"],"name":name,"version":active["version"],"sha256":active["sha256"],
        "size":active["size"],"architectures":active["architectures"],"smCounts":active["smCounts"],
        "path":path,"rel":relative(root,path)})
}

pub fn status(root: &Path, scan: &Value, options: &Value) -> Result<Value> {
    status_with_catalog(root, scan, options, &models::UNLOCKERS["asiPlugin"])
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
    let bits = chosen["bitness"].as_u64().unwrap_or(64);
    let target = if bits == 32 {
        dir.join("host64")
    } else {
        dir.to_owned()
    };
    let profile = PROFILES
        .get(string(&options["hardwareProfile"]))
        .unwrap_or(&PROFILES["rtx40_laptop"]);
    let active = model_paths(scan, dir, &target)
        .iter()
        .find(|p| p.exists())
        .map(|p| models::inspect(p, false))
        .unwrap_or_default();
    let sr = [
        Some(target.join(SR)),
        Some(dir.join(SR)),
        file(&scan["primaryDlss"]["path"]).map(Path::to_owned),
    ]
    .into_iter()
    .flatten()
    .find(|p| valid_sr(p));
    let version = sr.as_deref().and_then(|path| Version::open(path).number());
    let renderers = RENDERERS
        .into_iter()
        .filter(|name| has_addon(&target, name))
        .collect::<Vec<_>>();
    let mut consumers = renderers.clone();
    let feeder = format!("dlss5-feed.addon{bits}");
    let has_feeder = has_addon(dir, &feeder);
    let feeder_version = if has_feeder {
        consumers.push(&feeder);
        Version::open(&dir.join(&feeder)).number()
    } else {
        None
    };
    let install = &scan["install"];
    let route = if target_matches(root, exe, &install["exe"]) {
        string(&install["route"])
    } else {
        ""
    };
    let opti_installed = route == "optiscaler" && install["optiscaler"]["installed"] == true;
    let needs_feeder = bits == 32 || route == "feeder";
    let has_renderer =
        !renderers.is_empty() && (!needs_feeder || (has_feeder && (bits != 32 || bridge(&target))));
    let protected = exe.and_then(|exe| crate::storage::wuwa::game_root(root, exe));
    let proxy = if protected.is_some() {
        crate::storage::wuwa::inspect_proxy_with_catalog(
            dir,
            &Value::Null,
            file(&options["userDataDir"]),
            legacy,
        )
    } else {
        Value::Null
    };
    if proxy.is_object() {
        consumers.push("version.dll");
    }
    let consumer = if route == "optiscaler" {
        opti_installed
    } else {
        has_renderer || proxy.is_object()
    };
    let valid = active["valid"] == true;
    let mut missing = vec![];
    if !valid {
        missing.push(MODEL);
    }
    if sr.is_none() && !(opti_installed && chosen["hasNativeUpscaler"] == true) {
        missing.push(SR);
    }
    if !consumer {
        missing.push("RenoDX / Feeder / OptiScaler 神经渲染消费者组件");
    }
    let dependencies = json!({"hasNeuralDll":valid,"hasDlssSrDll":sr.is_some(),"hasFeeder":has_feeder,
        "feederFileVersion":feeder_version,"dlssSrVersion":version,"hasConsumer":consumer,
        "consumerAddons":consumers,"optiInstalled":opti_installed,"reshadeInstalled":scan["reshade"]["installed"]==true,
        "missing":missing});
    let gpu = string(&options["gpuName"]);
    let check = models::compatibility(
        if valid {
            &active
        } else {
            &models::catalog()[0]
        },
        gpu,
    );
    let available = models::list(
        file(&options["payloadDir"]),
        file(&options["userDataDir"]),
        gpu,
    )?;
    let latest = available
        .iter()
        .filter(|model| {
            model["availableOnDisk"] == true
                && matches!(
                    model["compatStatus"].as_str(),
                    Some("verified" | "experimental")
                )
        })
        .min_by_key(|model| model["role"] != "latest_compatible");
    let nr = saved(root, exe, scan);
    let enabled = if proxy.is_object() {
        proxy["nr"] == true
    } else if route == "optiscaler" {
        opti_installed
            && ini::get(&ini::read(&dir.join("OptiScaler.ini")), "DlssNr", "Enabled")
                .is_some_and(|s| s.eq_ignore_ascii_case("true"))
    } else if has_renderer {
        let render_ini = ini::read(&target.join("ReShade.ini"));
        let feeder_ini = if needs_feeder && dir != target {
            ini::read(&dir.join("ReShade.ini"))
        } else {
            render_ini.clone()
        };
        renderers
            .iter()
            .any(|name| ini::enable_addons(&render_ini, &[name]) == render_ini)
            && (!needs_feeder || ini::enable_addons(&feeder_ini, &[&feeder]) == feeder_ini)
    } else {
        false
    };
    let mode = if !valid || !enabled {
        "off"
    } else {
        match string(&nr["mode"]) {
            "oct2026_faster" => "latest_compatible",
            "" | "off" => match string(&active["knownModel"]["role"]) {
                "legacy" | "legacy_blackwell" | "stock_blackwell" => "legacy",
                _ => "latest_compatible",
            },
            other => other,
        }
    };
    let stacks = items(&CATALOG["runtimeStacks"]);
    let runtime = stacks
        .iter()
        .find(|s| s["dlssVersion"].as_str() == version.as_deref())
        .map(|s| &s["id"]);
    let configured = stacks
        .iter()
        .find(|s| s["id"] == nr["runtimeStack"])
        .map(|s| &s["id"]);
    let (status, badge) = if valid && check["status"] == "incompatible" {
        ("incompatible", "不兼容")
    } else if valid && missing.is_empty() {
        (
            if check["status"] == "verified" {
                "verified"
            } else {
                "experimental"
            },
            "文件已安装（需游戏验证）",
        )
    } else {
        ("untested", "尚未测试")
    };
    let mut report = json!({
        "ok":chosen.is_object(),"gameDir":root,"exePath":exe,"exeDir":dir,"api":chosen["apiLabel"],"bitness":bits,
        "mode":mode,"hardwareProfile":profile["id"],"rememberedModelId":remembered(&nr,&available,&active),
        "profileDetails":profile,"installed":valid&&consumer,"currentModel":current(root,&available,&active),
        "latestCompatibleModel":latest,"legacyModelAlias":(nr["modelId"]=="310.9.16-oct2026").then_some(&nr["modelId"]),
        "runtimeVersion":version,"configuredRuntimeStack":configured,"runtimeStack":runtime,"runtimeStacks":stacks,
        "gpuCompatibility":check,"dependencies":dependencies,"logs":logs::neural(root,Some(dir)),
        "overallStatus":status,"overallBadge":badge,"availableModels":available
    });
    if let Some(value) = scan.get("hasBackup") {
        report["hasBackup"] = value.clone();
    }
    if chosen.is_object() && chosen.get("apiLabel").is_none() {
        report.as_object_mut().unwrap().remove("api");
    }
    Ok(report)
}
