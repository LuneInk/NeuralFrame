//! Optional graphics backends. Only pinned files and known configurations
//! count as present. Receipts alone never establish successful execution.
mod install;
mod opti;
pub use install::{install_optional, validate_target};
mod standalone;
use super::{component_route, ini, items, relative, same, string};
use crate::{
    components,
    library::{inspection::hosts, miles},
    runtime, storage,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

const PROVIDER: &str = "Apex Neural Rendering FG";
const MOD: &str = "mfg-universal";
const INTEL: &str = "xemfg-intel";
const NOTICE: &str = "mfg-license";
const PLUGIN: &str = "OptiScaler/plugins/MFGUnlocker.asi";
const LICENSE: &str = "OptiScaler/plugins/MFG-Unlocker-LICENSE.txt";
const LEGACY_DELTA: &str = "9c54ac17483e3aa2bf7d65bd934823d89141e5d7addc39565c599e733dbce561";
static HISTORY: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../../../src/core/anr-previous.json"))
        .expect("ANR compatibility history")
});
static HOSTS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../../../src/core/scan-hosts.json"))
        .expect("graphics hosts")
});

fn pack(id: &str) -> &'static Value {
    items(&runtime::catalog()["packs"])
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or(&Value::Null)
}
fn basename(name: &str) -> &str {
    name.rsplit(['\\', '/']).next().unwrap_or_default()
}
fn member<'a>(pack: &'a Value, end: &str) -> &'a Value {
    items(&pack["files"])
        .iter()
        .find(|item| string(&item["path"]).ends_with(end))
        .unwrap_or(&Value::Null)
}
fn matches(file: &Path, spec: &Value) -> bool {
    file.symlink_metadata()
        .is_ok_and(|m| m.is_file() && !storage::is_redirect(&m) && spec["size"] == m.len())
        && storage::sha256(file).is_ok_and(|sha| spec["sha256"] == sha)
}
fn checked(dir: &Path, name: &str) -> Result<PathBuf> {
    Ok(storage::checked_child(dir, name)?)
}
fn by_version(version: &Value, sha: &Value, profile: Option<&Path>) -> Value {
    let Some(hash) = sha.as_str().filter(|s| !s.is_empty()) else {
        return items(&components::engines()[MOD]["versions"])
            .iter()
            .find(|s| s["version"] == *version)
            .cloned()
            .unwrap_or_default();
    };
    let mut info = components::engine_info(MOD, hash);
    if info["verified"] != true
        && let Some(profile) = profile
    {
        let index = components::patches::Index::read(profile);
        info = components::info(MOD, index.engine(MOD, hash));
    }
    if info["version"] == *version && info["verified"] == true {
        info
    } else {
        Value::Null
    }
}
fn copy_keys(output: &mut Value, source: &Value, keys: &[&str]) {
    for &key in keys {
        if let Some(v) = source.get(key) {
            output[key] = v.clone();
        }
    }
}
fn read_config(path: &Path) -> Result<String> {
    if !path.exists() {
        return Ok(String::new());
    }
    let m = path.symlink_metadata()?;
    ensure!(
        m.is_file() && !storage::is_redirect(&m) && m.len() <= 4 * 1024 * 1024,
        "配置文件无效：{}",
        path.display()
    );
    Ok(super::shared::ConfigText::parse(path, &fs::read(path)?)?.text)
}
fn addon_base(root: &Path, dir: &Path, text: &str) -> Result<PathBuf> {
    let base = match ini::get(text, "Libraries", "OptiDllPath") {
        Some(path) if !path.eq_ignore_ascii_case("auto") => std::path::absolute(dir.join(path))?,
        _ if dir.join("OptiScaler").exists() => dir.join("OptiScaler"),
        _ => dir.to_owned(),
    };
    checked(root, &relative(root, &base.join("custom").join(PROVIDER)))
}
fn anr_version(hash: &str) -> Option<&'static str> {
    for id in ["anr", "anr-addon"] {
        let release = pack(id);
        if member(release, "/nvngx_dlssg.dll")["sha256"] == hash {
            return release["version"].as_str();
        }
    }
    if hash == "be9a9c4f21c89cbae993f1c2f5df0685e3f530bf9f2e565e22958dd062c9c12c" {
        return Some("B18");
    }
    HISTORY
        .as_object()?
        .iter()
        .find(|(_, v)| v["nvngx_dlssg.dll"] == hash)
        .map(|(id, _)| id.as_str())
}
fn anr_host(root: &Path, exe: &Path, receipt: &Value, external: bool) -> Result<()> {
    let bin = exe.parent().unwrap_or(root);
    let text = read_config(&checked(bin, "OptiScaler.ini")?)?;
    let live = addon_base(root, bin, &text)?;
    let expected = if external {
        receipt["providerDir"]
            .as_str()
            .map(|name| checked(root, name))
            .transpose()?
    } else {
        Some(bin.join("OptiScaler/custom").join(PROVIDER))
    };
    ensure!(
        expected.is_some_and(|p| same(&p.to_string_lossy(), &live.to_string_lossy()))
            && hosts::Config::parse(&text).is_some_and(|c| c.accepts(exe, true))
            && ini::get(&text, "FrameGen", "FGInput")
                .is_some_and(|s| s.eq_ignore_ascii_case("nvngxfg"))
            && ini::get(&text, "FrameGen", "FGNvngxReplacement") == Some(PROVIDER),
        "OptiScaler 已更换 ANR 帧生成输入、提供程序或组件目录。"
    );
    Ok(())
}
fn sm86_pack(route: &str, id: &str, profile: Option<&Path>) -> Result<Value> {
    let mut selected = pack(id).clone();
    if selected.is_null()
        && let Some(profile) = profile
    {
        selected = components::patches::Index::read(profile)
            .packs
            .into_iter()
            .find(|p| p["id"] == id)
            .unwrap_or_default();
    }
    ensure!(
        matches!(route, "sm86" | "sm86-delta") && selected["component"] == route,
        "所选 sm86 版本与当前路线不匹配。"
    );
    Ok(selected)
}
fn quality(route: &str, id: &str) -> bool {
    !id.is_empty() && id != route && id != "sm86-042-stock"
}
/// A pre-build-ID receipt means the original downstream 0.4.2 build.
/// This check gets only the receipt for the same executable and route.
pub fn assert_sm86_selection(id: &str, receipt: &Value, profile: &Path) -> Result<()> {
    let selected = sm86_pack(
        "sm86",
        if id.is_empty() {
            "sm86-043-bugfix2-stock"
        } else {
            id
        },
        Some(profile),
    )?;
    if selected["repository"] == components::providers()["sm86-complete"]["repo"] {
        ensure!(
            receipt.is_object()
                && selected["id"]
                    == receipt["graphicsRoute"]["buildId"]
                        .as_str()
                        .unwrap_or("sm86"),
            "此 sm86 版本仅供已安装它的游戏继续使用。新安装请选择原版。"
        );
    }
    Ok(())
}

pub fn inspect(root: &Path, manifest: &Value, profile: Option<&Path>) -> Result<Value> {
    let route = string(&manifest["route"]);
    if !component_route(route) && route != "hud" {
        return Ok(Value::Null);
    }
    let exe = checked(root, string(&manifest["game"]["exe"]))?;
    match route {
        "xemfg" | "mfg-scene-feed" => {
            return Ok(standalone::inspect(root, &exe, manifest, profile));
        }
        "xemfg-optiscaler" => return Ok(opti::xemfg(root, &exe, manifest, profile)),
        "optifg" => return Ok(opti::optifg(&exe, manifest)),
        _ => {}
    }
    let anr = route.starts_with("anr");
    let sm86 = route.starts_with("sm86");
    let delta = route == "sm86-delta";
    let receipt = &manifest["graphicsRoute"];
    let files = receipt["files"].as_object();
    let settings = items(&receipt["settings"]);
    let mut complete = files.is_some();
    for rel in files
        .into_iter()
        .flat_map(|f| f.keys().map(String::as_str))
        .chain(settings.iter().map(string))
    {
        if !checked(root, rel)?.exists() {
            complete = false;
            break;
        }
    }
    let mut result = json!({"route":route,"exePath":exe,"filesPresent":complete});
    if anr {
        let external = route == "anr-addon";
        if external
            && !hosts::supports_host(&exe, string(&manifest["game"]["api"]), "FGNvngxReplacement")
        {
            result["filesPresent"] = false.into();
            result["error"] =
                "ANR 附加包需要当前游戏可加载、支持自定义帧生成提供程序的 OptiScaler。".into();
        } else if let Err(error) = anr_host(root, &exe, receipt, external) {
            result["error"] = error.to_string().into();
        }
    }
    let selected = if sm86 {
        match sm86_pack(route, receipt["buildId"].as_str().unwrap_or(route), profile) {
            Ok(pack) => {
                result["buildId"] = pack["id"].clone();
                pack
            }
            Err(e) => {
                result["filesPresent"] = false.into();
                result["error"] = e.to_string().into();
                copy_keys(&mut result, receipt, &["buildId"]);
                return Ok(result);
            }
        }
    } else {
        pack(route).clone()
    };
    let core = member(
        &selected,
        if sm86 {
            "/version.dll"
        } else {
            "/nvngx_dlssg.dll"
        },
    );
    let provider = files.into_iter().flatten().find(|(name, sha)| {
        core.is_object()
            && basename(name).eq_ignore_ascii_case(basename(string(&core["path"])))
            && (anr || sm86 || **sha == core["sha256"])
    });
    if let Some((name, hash)) = provider {
        let path = checked(root, name)?;
        let current = *hash == core["sha256"];
        let version = if current {
            selected["version"].as_str()
        } else if delta && hash == LEGACY_DELTA {
            Some("0.4.2+rtxfg.1")
        } else if anr {
            anr_version(string(hash))
        } else {
            None
        };
        let size = path.metadata().map_or(0, |m| m.len());
        let valid_size = if current {
            core["size"] == size
        } else {
            size > 0 && size < 32 * 1024 * 1024
        };
        if let Some(version) = version
            && valid_size
            && storage::sha256(&path).is_ok_and(|value| *hash == value)
        {
            result["providerVersion"] = version.into();
        } else if anr || sm86 {
            result["filesPresent"] = false.into();
            result["error"] = if anr {
                "ANR 提供程序与部署记录不一致。"
            } else {
                "sm86 入口与部署记录不一致。"
            }
            .into();
        }
    } else if sm86 {
        result["filesPresent"] = false.into();
        result["error"] = "sm86 入口与部署记录不一致。".into();
    }
    let config = if anr { "nr_fg.ini" } else { "dlssg_sm86.ini" };
    let Some(rel) = settings.iter().map(string).find(|v| basename(v) == config) else {
        return Ok(result);
    };
    let text = match checked(root, rel).and_then(|p| read_config(&p)) {
        Ok(text) => text,
        Err(error) => {
            result["error"] = error.to_string().into();
            return Ok(result);
        }
    };
    let get = |section: &str, key: &str| ini::get(&text, section, key);
    let engine = (!anr)
        .then(|| get("FrameGeneration", "Engine"))
        .flatten()
        .filter(|s| matches!(*s, "DLSS" | "XeSS"));
    let raw = if anr {
        get("", "max_generated")
    } else {
        get("FrameGeneration", "MaxGeneratedFrames")
    };
    let min = if delta && miles(&exe) { 0 } else { 1 };
    let max = if engine == Some("XeSS") { 3 } else { 5 };
    let frames = raw
        .and_then(|s| {
            if s.is_empty() {
                Some(0.0)
            } else {
                s.parse::<f64>().ok()
            }
        })
        .filter(|n| n.fract() == 0.0 && *n >= min as f64 && *n <= max as f64)
        .map(|n| n as u32);
    let mut invalid = Vec::new();
    if frames.is_none() {
        invalid.push(if anr {
            "max_generated"
        } else {
            "MaxGeneratedFrames"
        });
    }
    if let Some(engine) = engine {
        result["engine"] = engine.into();
    } else if !anr {
        invalid.push("Engine");
    }
    if anr {
        match get("", "scene_cut") {
            Some(v @ ("0" | "1")) => result["sceneCut"] = (v == "1").into(),
            _ => invalid.push("scene_cut"),
        }
    } else if let Some(v @ ("0" | "1")) = get("General", "Enabled") {
        result["enabled"] = (v == "1").into();
    }
    if sm86 {
        let value = |section: &str, key: &str, default: &str| {
            Value::String(
                get(section, key)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(default)
                    .to_owned(),
            )
        };
        result["srMode"] = value("SuperResolution", "Mode", "Off");
        if quality(route, string(&selected["id"])) {
            result["dlssQuality"] = value("DLSSG", "Mode", "Quality");
            result["xessQuality"] = value("XeSSFG", "Mode", "Quality");
            result["rrMode"] = value("RayReconstruction", "Mode", "Off");
        }
    }
    if min == 0 && frames == Some(0) {
        result["driverDefault"] = true.into();
    }
    if !receipt["nativeRuntimes"].is_null() && receipt["nativeRuntimes"] != false {
        result["nativeRuntimes"] = receipt["nativeRuntimes"].clone();
    }
    if !invalid.is_empty() {
        result["error"] = format!("请检查配置文件中的 {}", invalid.join("、")).into();
    }
    result["neural"] = receipt["neural"]
        .as_bool()
        .unwrap_or_else(|| {
            manifest["neuralRendering"].is_object() && manifest["neuralRendering"]["mode"] != "off"
        })
        .into();
    result["multiplier"] = json!(frames.map(|n| n + 1));
    Ok(result)
}
