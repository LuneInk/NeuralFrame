//! A ReShade DLL must be reachable from the selected renderer. A plain
//! ReShadeNN.dll beside an executable is not evidence of an active loader.
use super::{Path, Value, hosts, json, matches_exe, routes, text};
use crate::{
    hardware::enhanced::ini,
    library::{read_metadata, resolve, version::Version},
    pe::Pe,
    runtime::catalog,
    scan::find_markers,
    storage::{self, transaction::Transaction},
};
use std::{fs, path::PathBuf};

fn exists(file: &Path, tx: Option<&Transaction>) -> bool {
    tx.map_or_else(|| file.exists(), |tx| tx.exists(file))
}
fn source(file: &Path, tx: Option<&Transaction>) -> Option<PathBuf> {
    match tx {
        Some(tx) => tx.effective(file),
        None => Some(file.to_owned()),
    }
}
fn config(file: &Path, tx: Option<&Transaction>) -> Option<String> {
    if !exists(file, tx) {
        return Some(String::new());
    }
    let bytes = match source(file, tx) {
        Some(file) => read_metadata(&file, 4 * 1024 * 1024)?,
        None => tx?.read(file).ok()?,
    };
    if bytes.len() > 4 * 1024 * 1024 {
        return None;
    }
    if bytes.starts_with(&[0xff, 0xfe]) && bytes.len() % 2 != 0 {
        return None;
    }
    let text = ini::decode(&bytes);
    (!text.contains('\0')).then_some(text)
}

fn checked(root: &Path, path: &Path) -> Option<PathBuf> {
    let resolved = resolve(path);
    let relative = resolved.strip_prefix(root).ok()?.to_str()?;
    storage::checked_child(root, relative).ok()
}

fn matches_release(file: &Path, name: &str) -> bool {
    let Some(size) = file
        .metadata()
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len())
    else {
        return false;
    };
    let suffix = format!("/{name}");
    catalog()["packs"]
        .as_array()
        .and_then(|packs| packs.iter().find(|pack| pack["id"] == "localization"))
        .and_then(|pack| pack["files"].as_array())
        .and_then(|files| {
            files
                .iter()
                .find(|item| text(&item["path"]).ends_with(&suffix))
        })
        .is_some_and(|item| {
            item["size"] == size
                && storage::sha256(file).is_ok_and(|digest| item["sha256"] == digest)
        })
}

fn bitness(file: &Path, dll_only: bool) -> u32 {
    Pe::open(file)
        .ok()
        .flatten()
        .and_then(|pe| pe.bitness(dll_only, false))
        .unwrap_or_default()
}

struct Host {
    missing: Vec<&'static str>,
    opti_loader: bool,
    version: Option<String>,
    hooks: Vec<&'static str>,
    installed: Option<String>,
    addon: bool,
    dll_matches: bool,
}

fn host(exe: &Value, requested: &str, tx: Option<&Transaction>) -> Option<Host> {
    let path = Path::new(exe["path"].as_str()?);
    let bin = path.parent()?;
    let bits = exe["bitness"].as_u64()? as u32;
    let api = text(&exe["api"]);
    let file = |name: &str| source(&bin.join(name), tx);
    let wrappers: &[&str] = match api {
        "d3d8" => &["D3D8.dll"],
        "ddraw" => &["DDraw.dll", "D3DImm.dll"],
        "d3d9" if file("D3D9.dll").is_some_and(|p| Version::open(&p).mentions("dgVoodoo")) => {
            &["D3D9.dll"]
        }
        _ => &[],
    };
    let missing = wrappers
        .iter()
        .copied()
        .filter(|name| {
            file(name).is_none_or(|file| {
                !Version::open(&file).mentions("dgVoodoo") || bitness(&file, false) != bits
            })
        })
        .collect();
    let translated = !wrappers.is_empty();
    let (dx11, dx12) = if translated {
        let output = ini::get(
            &config(&bin.join("dgVoodoo.conf"), tx)?,
            "General",
            "OutputAPI",
        )
        .unwrap_or_default()
        .to_ascii_lowercase();
        (output.starts_with("d3d11"), output.starts_with("d3d12"))
    } else {
        (
            api == "dxgi" && exe["apiLabel"] == "DirectX 11",
            api == "dxgi" && exe["apiLabel"] == "DirectX 12",
        )
    };
    let mut hooks = match api {
        "opengl" => vec!["opengl32.dll"],
        "d3d9" if !translated => vec!["d3d9.dll"],
        _ if dx11 && requested == "d3d11" => vec!["d3d11.dll", "dxgi.dll"],
        _ if dx11 => vec!["dxgi.dll", "d3d11.dll"],
        _ if dx12 => vec!["dxgi.dll", "d3d12.dll"],
        _ => vec!["dxgi.dll"],
    };
    if Pe::open(path)
        .ok()
        .flatten()
        .and_then(|mut pe| pe.imports().ok())
        .is_some_and(|imports| imports.iter().any(|name| name == "dinput8.dll"))
    {
        hooks.push("dinput8.dll");
    }
    let mut names: Vec<String> = hooks.iter().map(|s| (*s).to_owned()).collect();
    let opti = bin.join("OptiScaler.ini");
    let opti_loader = api == "dxgi"
        && bits == 64
        && exists(&opti, tx)
        && hosts::supports_host_staged(path, "dxgi", "LoadReShade", tx);
    let chain = opti_loader
        && ini::get(&config(&opti, tx)?, "Plugins", "LoadReshade")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
    let legacy = api == "opengl"
        && bits == 32
        && file("winmm.dll").is_some_and(|file| matches_release(&file, "winmm.dll"));
    if chain || legacy {
        names.push(format!("ReShade{bits}.dll"));
    }
    let loaders = [
        "winmm.dll",
        "version.dll",
        "dinput8.dll",
        "dbghelp.dll",
        "dbgcore.dll",
        "winhttp.dll",
    ];
    if hooks.iter().chain(loaders.iter()).any(|name| {
        file(name).is_some_and(|file| {
            bitness(&file, false) == bits && Version::open(&file).mentions("ASI Loader")
        })
    }) {
        let entries = if let Some(tx) = tx {
            tx.read_dir(bin).ok()?
        } else {
            fs::read_dir(bin)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .collect()
        };
        names.extend(
            entries
                .into_iter()
                .filter_map(|entry| entry.file_name()?.to_str().map(str::to_owned))
                .filter(|name| name.to_ascii_lowercase().ends_with(".asi")),
        );
    }
    let mut host = Host {
        missing,
        opti_loader,
        version: None,
        hooks,
        installed: None,
        addon: false,
        dll_matches: false,
    };
    for name in names {
        let Some(file) = file(&name) else { continue };
        let version = Version::open(&file);
        if !version.mentions("ReShade") {
            continue;
        }
        let addon = find_markers(&file, &["Searching for add-ons".to_owned()])
            .is_ok_and(|matches| !matches.is_empty());
        let dll_matches = bitness(&file, true) == bits;
        if host.installed.is_none() || addon && dll_matches {
            host.installed = Some(name);
            host.version = version.number();
            host.addon = addon;
            host.dll_matches = dll_matches;
        }
        if addon && dll_matches {
            break;
        }
    }
    Some(host)
}

pub fn addon_proxy(exe: &Value, requested_proxy: &str) -> Value {
    addon_proxy_staged(exe, requested_proxy, None)
}

pub fn monitor_host(exe: &Value, requested_proxy: &str, tx: Option<&Transaction>) -> Value {
    let Some(host) = host(exe, requested_proxy, tx) else {
        return Value::Null;
    };
    let kind = host
        .installed
        .as_deref()
        .map(|name| match name.to_ascii_lowercase().as_str() {
            "reshade32.dll" | "reshade64.dll" => "preloader",
            s if s.ends_with(".asi") => "asi",
            _ => "proxy",
        });
    json!({"host":{"installed":host.installed.is_some(),"file":host.installed,"kind":kind,"version":host.version,
        "addonSupport":host.addon},"optiLoader":host.opti_loader,"missingWrappers":host.missing,"hooks":host.hooks})
}

pub fn addon_proxy_staged(exe: &Value, requested_proxy: &str, tx: Option<&Transaction>) -> Value {
    let Some(host) = host(exe, requested_proxy, tx) else {
        return json!({"issue":"配置文件无效。","installed":false,"avoidedConflict":null});
    };
    let bin = Path::new(text(&exe["path"])).parent().unwrap();
    let hook = host.installed.as_deref().or_else(|| {
        host.hooks
            .iter()
            .copied()
            .find(|name| !exists(&bin.join(name), tx))
    });
    let mut result = json!({"installed":host.installed.is_some(),"avoidedConflict":null});
    if !host.missing.is_empty() {
        result["issue"] = json!("缺少游戏渲染器使用的 dgVoodoo 包装器。");
    } else if host.installed.is_some() && !host.dll_matches {
        result["issue"] = json!("已有 ReShade 架构不匹配。");
    } else if host.installed.is_some() && !host.addon {
        result["issue"] = json!("现有 ReShade 未提供 add-on 支持。");
    } else if let Some(name) = hook {
        result["hook"] = json!(name);
        if name != host.hooks[0] && exists(&bin.join(host.hooks[0]), tx) {
            result["avoidedConflict"] = json!(host.hooks[0])
        }
    } else {
        result["issue"] = json!(format!(
            "目标已由游戏或其他插件使用：{}",
            host.hooks.join(" / ")
        ));
    }
    result
}

fn monitor(root: &Path, exe: &Value, deployment: &Value) -> Option<Value> {
    let path = Path::new(exe["path"].as_str()?);
    let bin = path.parent()?;
    let name = format!("dlss5-zh-cn.addon{}", exe["bitness"].as_u64()?);
    let config = config(&checked(root, &bin.join("ReShade.ini"))?, None)?;
    let directory = ini::get(&config, "ADDON", "AddonPath").unwrap_or(".");
    let file = checked(root, &bin.join(directory).join(&name))?;
    let mut installed = false;
    if matches_release(&file, &name) {
        let target = deployment.get("game").unwrap_or(deployment);
        let same = matches_exe(root, target, path);
        let mut current = exe.clone();
        if text(&exe["api"]).is_empty() && same {
            current["api"] = target["api"].clone();
            current["apiLabel"] = target["apiLabel"].clone();
        }
        if routes::supports_monitor(&current) {
            let active = if current["api"] == "vulkan" {
                same && target["api"] == "vulkan"
                    && deployment["vulkanLayer"]["manifest"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && Path::new(s).exists())
            } else {
                let loaded = host(&current, "", None)?;
                loaded.missing.is_empty()
                    && loaded.addon
                    && loaded.installed.is_some_and(|file| {
                        bitness(&bin.join(file), false) as u64
                            == exe["bitness"].as_u64().unwrap_or_default()
                    })
            };
            installed = active && ini::enable_addons(&config, &[&name]) == config;
        }
    }
    let setting = |key: &str, max: u8| {
        ini::get(&config, "DLSS5Swapper.HUD", key)
            .filter(|s| s.len() == 1)
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|n| *n <= max)
    };
    Some(
        json!({"installed":installed,"mode":setting("Mode",2).unwrap_or(if installed{0}else{1}),"corner":setting("Corner",3).unwrap_or(1)}),
    )
}

pub fn inspect_performance_monitor(root: &Path, target: &Value, install: &Value) -> Value {
    monitor(root, target, install).unwrap_or_else(|| json!({"installed":false}))
}
