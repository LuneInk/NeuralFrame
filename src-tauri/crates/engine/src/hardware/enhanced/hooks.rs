//! Locate a ReShade add-on host without replacing someone else's proxy.
//! Pass the staged view during route changes, including simulated restores.
use crate::{
    library::version::Version, pe::Pe, scan::find_markers, storage::transaction::Transaction,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn backing(file: &Path, tx: Option<&Transaction>) -> Option<PathBuf> {
    match tx {
        Some(tx) => tx.effective(file),
        None => file.is_file().then(|| file.into()),
    }
}

pub(super) fn addon(file: &Path, require_version: bool) -> bool {
    let version = Version::open(file).mentions("ReShade");
    if require_version && !version {
        return false;
    }
    let markers =
        find_markers(file, &["ReShade".into(), "Searching for add-ons".into()]).unwrap_or_default();
    (version || markers.iter().any(|m| m == "ReShade"))
        && markers.iter().any(|m| m == "Searching for add-ons")
}

fn foreign(file: &Path, tx: Option<&Transaction>) -> bool {
    if !tx.map_or_else(|| file.exists(), |tx| tx.exists(file)) {
        return false;
    }
    match backing(file, tx) {
        Some(path) => !Version::open(&path).mentions("ReShade") && !addon(&path, false),
        None => true,
    }
}

pub(super) fn existing_proxy(dir: &Path, tx: Option<&Transaction>) -> Option<String> {
    let entries = match tx {
        Some(tx) => tx.read_dir(dir).unwrap_or_default(),
        None => fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect(),
    };
    for name in [
        "dxgi.dll",
        "d3d12.dll",
        "d3d11.dll",
        "d3d9.dll",
        "opengl32.dll",
        "dinput8.dll",
    ] {
        let file = entries.iter().find(|file| {
            file.file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
        });
        if let Some(file) = file
            && let Some(path) = backing(file, tx)
            && Version::open(&path).mentions("ReShade")
        {
            return file.file_name().map(|s| s.to_string_lossy().into_owned());
        }
    }
    None
}

fn selection(hook: &str, avoid: Option<&str>) -> Value {
    json!({"hook":hook,"proxy":hook.to_ascii_lowercase().trim_end_matches(".dll"),"avoidedConflict":avoid})
}

pub fn select_safe_reshade_hook(
    exe_dir: &Path,
    api: &str,
    api_label: &str,
    requested_proxy: &str,
    tx: Option<&Transaction>,
) -> Result<Value> {
    let wrapped = matches!(api, "d3d8" | "d3d9" | "ddraw");
    let effective = if wrapped || api == "d3d10" {
        "dxgi"
    } else {
        api
    };
    let proxy = requested_proxy.to_ascii_lowercase();
    let preferred = match (effective, proxy.strip_suffix(".dll").unwrap_or(&proxy)) {
        ("opengl", _) => "opengl32.dll",
        ("dxgi", "d3d12") => "d3d12.dll",
        ("dxgi", "d3d11") => "d3d11.dll",
        ("dxgi", "dinput8") => "dinput8.dll",
        _ => "dxgi.dll",
    };
    let conflict = foreign(&exe_dir.join(preferred), tx);
    if let Some(existing) = existing_proxy(exe_dir, tx)
        && !(wrapped && existing.eq_ignore_ascii_case("d3d9.dll"))
    {
        return Ok(selection(
            &existing,
            (conflict && !existing.eq_ignore_ascii_case(preferred)).then_some(preferred),
        ));
    }
    if !conflict {
        return Ok(selection(preferred, None));
    }
    let fallbacks: &[&str] = match (wrapped, effective, api_label.contains("12")) {
        (true, _, _) => &["d3d11.dll"],
        (_, "dxgi", true) => &["d3d12.dll", "dinput8.dll", "d3d11.dll"],
        (_, "dxgi", false) => &["d3d11.dll", "dinput8.dll", "d3d12.dll"],
        _ => &["dinput8.dll"],
    };
    for &name in fallbacks {
        if name != preferred && !foreign(&exe_dir.join(name), tx) {
            return Ok(selection(name, Some(preferred)));
        }
    }
    let mut result = selection(preferred, None);
    result["unavailable"] = true.into();
    Ok(result)
}

pub fn layer_info(file: &Path, tx: Option<&Transaction>) -> Value {
    const MAX: u64 = 1024 * 1024;
    if let Some(path) = backing(file, tx)
        && fs::metadata(path).map_or(true, |m| m.len() > MAX)
    {
        return Value::Null;
    }
    let bytes = match tx {
        Some(tx) => tx.read(file).ok(),
        None => fs::read(file).ok(),
    };
    bytes
        .filter(|bytes| bytes.len() <= MAX as usize)
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .map(|v| v["layer"].clone())
        .unwrap_or_default()
}

pub fn addon_layer(
    file: &Path,
    bitness: u32,
    layer: Option<&Value>,
    tx: Option<&Transaction>,
) -> bool {
    let info;
    let layer = match layer {
        Some(layer) => layer,
        None => {
            info = layer_info(file, tx);
            &info
        }
    };
    if layer["name"] != "VK_LAYER_reshade" || layer["type"] != "GLOBAL" {
        return false;
    }
    let Some(name) = layer["library_path"].as_str().filter(|s| !s.is_empty()) else {
        return false;
    };
    let dll = file
        .parent()
        .unwrap_or(Path::new(""))
        .join(name.replace('/', "\\"));
    let Some(path) = backing(&dll, tx) else {
        return false;
    };
    let Some(mut pe) = Pe::open(&path).ok().flatten() else {
        return false;
    };
    pe.bitness(false, false) == Some(bitness)
        && pe.has_exports(
            &["vkGetInstanceProcAddr".into(), "vkGetDeviceProcAddr".into()],
            None,
        )
        && addon(&path, true)
}

pub fn prepare_reshade_host(
    tx: &mut Transaction,
    exe: &Value,
    manifest: &mut Value,
    options: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    use crate::{library::details, review::rejected, storage::registration::vulkan};
    let path = super::file(&exe["path"])
        .ok_or_else(|| rejected("errNoExe", "未在游戏目录中找到可执行文件"))?;
    let dir = path.parent().unwrap_or(tx.root()).to_owned();
    let source = Path::new(super::string(&options["payloadDir"])).join("reshade-vulkan");
    let bits = exe["bitness"].as_u64().unwrap_or_default() as u32;
    if exe["api"] == "vulkan" {
        let profile = super::file(&options["userDataDir"])
            .ok_or_else(|| rejected("errUnsafeTarget", "缺少当前用户目录。"))?;
        manifest["vulkanLayer"] = vulkan::register(tx, &source, profile, bits, true)?;
        vulkan::retire_dxgi(tx, manifest, &dir)?;
        return Ok(());
    }
    let host = details::addon_proxy_staged(exe, super::string(&options["reshadeProxy"]), Some(tx));
    if let Some(issue) = host["issue"].as_str() {
        return Err(rejected("errGraphicsRoute", issue));
    }
    if host["installed"] == true {
        return Ok(());
    }
    let hook = super::string(&host["hook"]);
    let dest = dir.join(hook);
    let src = vulkan::checked_file(&source, &format!("ReShade{bits}.dll"))?;
    tx.copy_tracked(
        manifest,
        &src,
        &dest,
        &json!({"kind":"reshade","expectedBefore":null}),
    )?;
    manifest["reshade"]["installedByUs"] = true.into();
    manifest["reshade"]["file"] = hook.into();
    log(
        json!({"code":"reshadeInstalled","params":{"version":super::ownership::version(tx,&dest),"file":hook,"bitness":bits}}),
    );
    Ok(())
}
