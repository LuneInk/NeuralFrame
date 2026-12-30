//! Common ReShade host checks for Classic and Feeder installs. Inspect the
//! staged file contents, since switching routes may have removed a proxy.
use super::*;
use crate::{library::foreign::proxy_product, scan::find_markers};

pub fn hook_for_api(api: &str, proxy: &str) -> &'static str {
    let lower = proxy.to_ascii_lowercase();
    match (api, lower.strip_suffix(".dll").unwrap_or(&lower)) {
        ("opengl", _) => "opengl32.dll",
        ("dxgi", "d3d11") => "d3d11.dll",
        ("dxgi", "d3d12") => "d3d12.dll",
        ("dxgi" | "d3d9", "dinput8") => "dinput8.dll",
        ("d3d9", _) => "d3d9.dll",
        _ => "dxgi.dll",
    }
}
fn addon(path: &Path, version: &Version) -> bool {
    let markers =
        find_markers(path, &["ReShade".into(), "Searching for add-ons".into()]).unwrap_or_default();
    (version.mentions("ReShade") || markers.iter().any(|s| s == "ReShade"))
        && markers.iter().any(|s| s == "Searching for add-ons")
}
fn wrapper(path: &Path, bits: u32, version: &Version) -> bool {
    if bitness(path, true) != Some(bits) || version.mentions("ReShade") {
        return false;
    }
    if version.mentions("DXVK") || version.mentions("vkd3d") {
        return true;
    }
    let found = find_markers(
        path,
        &["DXVK", "vkd3d", "vkGetInstanceProcAddr", "ReShade"].map(String::from),
    )
    .unwrap_or_default();
    let has = |s: &str| found.iter().any(|v| v == s);
    !has("ReShade") && has("vkGetInstanceProcAddr") && (has("DXVK") || has("vkd3d"))
}
pub fn inspect_reshade(tx: &Transaction, dir: &Path) -> Value {
    let entries = tx.read_dir(dir).unwrap_or_default();
    let mut names = [
        "dxgi.dll",
        "d3d12.dll",
        "d3d11.dll",
        "d3d9.dll",
        "opengl32.dll",
        "dinput8.dll",
    ]
    .map(String::from)
    .to_vec();
    names.extend(
        entries
            .iter()
            .filter_map(|path| path.file_name()?.to_str())
            .filter(|s| s.to_ascii_lowercase().ends_with(".asi"))
            .map(str::to_owned),
    );
    names.extend(["ReShade32.dll", "ReShade64.dll"].map(String::from));
    for name in names {
        let Some(file) = entries
            .iter()
            .find(|p| p.file_name().is_some_and(|s| s.eq_ignore_ascii_case(&name)))
        else {
            continue;
        };
        let Some(path) = tx.effective(file) else {
            continue;
        };
        let version = Version::open(&path);
        if !version.mentions("ReShade") {
            continue;
        }
        let kind = match name.to_ascii_lowercase().as_str() {
            "reshade32.dll" | "reshade64.dll" => "preloader",
            s if s.ends_with(".asi") => "asi",
            _ => "proxy",
        };
        return json!({"installed":true,"file":file.file_name().and_then(|n|n.to_str()),"kind":kind,
            "version":version.number(),"addonSupport":addon(&path,&version)});
    }
    json!({"installed":false,"file":null,"kind":null,"version":null,"addonSupport":false})
}

fn conflict(rel: &str, file: Option<&Path>) -> anyhow::Error {
    let product = file
        .and_then(proxy_product)
        .map(|v| format!(" · {v}"))
        .unwrap_or_default();
    JournalError::Rejected(
        "errLoaderConflict",
        format!("errLoaderConflict: {rel}{product}"),
    )
    .into()
}

pub fn assert_loader_compatible(tx: &Transaction, config: &Value, manifest: &Value) -> Result<()> {
    let exe = Path::new(text(&config["exePath"]));
    let dir = exe.parent().ok_or(JournalError::Unsafe)?;
    let api = text(&config["api"]);
    let route = text(&config["route"]);
    let bits = config["bitness"].as_u64().unwrap_or(64) as u32;
    let hook = if api == "opengl" {
        "opengl32.dll"
    } else if hook_for_api("dxgi", text(&config["reshadeProxy"])) == "d3d11.dll" {
        "d3d11.dll"
    } else {
        "dxgi.dll"
    };
    let reshade = inspect_reshade(tx, dir);
    if reshade["kind"] == "asi" && (route == "feeder" || reshade["addonSupport"] != true) {
        return Err(conflict(text(&reshade["file"]), None));
    }
    let mut count = 0;
    for file in tx.read_dir(dir)? {
        let name = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "dxgi.dll"
                | "ddraw.dll"
                | "d3dimm.dll"
                | "d3d8.dll"
                | "d3d9.dll"
                | "d3d10.dll"
                | "d3d10core.dll"
                | "d3d11.dll"
                | "d3d12.dll"
                | "opengl32.dll"
                | "reshade32.dll"
                | "reshade64.dll"
        ) {
            continue;
        }
        let rel = tx.relative(&file)?;
        let original = tx.effective(&file).ok_or_else(|| conflict(&rel, None))?;
        let owned = recorded(manifest, &rel);
        let version = Version::open(&original);
        let is_reshade = version.mentions("ReShade");
        if matches!(name.as_str(), "reshade32.dll" | "reshade64.dll") {
            if owned
                || (route == "feeder"
                    && api == "opengl"
                    && bits == 32
                    && name == "reshade32.dll"
                    && bitness(&original, false) == Some(32)
                    && is_reshade)
            {
                continue;
            }
            return Err(conflict(&name, None));
        }
        if is_reshade {
            count += 1;
            if count > 1 {
                return Err(conflict(
                    &format!("Multiple ReShade hooks: {}", dir.display()),
                    None,
                ));
            }
        }
        if owned || (api == "vulkan" && route == "feeder" && wrapper(&original, bits, &version)) {
            continue;
        }
        if is_reshade
            && bitness(&original, false) == Some(bits)
            && reshade["kind"] != "asi"
            && (if route == "native" {
                reshade["addonSupport"] == true
            } else {
                name == hook && api != "vulkan"
            })
        {
            continue;
        }
        let dg = matches!(api, "ddraw" | "d3d8" | "d3d9")
            && (name == format!("{api}.dll") || (api == "ddraw" && name == "d3dimm.dll"));
        if dg && version.mentions("dgVoodoo") && bitness(&original, false) == Some(bits) {
            continue;
        }
        return Err(conflict(&rel, Some(&original)));
    }
    Ok(())
}

pub(super) fn backup_config(tx: &mut Transaction, manifest: &mut Value, dir: &Path) -> Result<()> {
    let file = child(dir, "ReShade.ini")?;
    if !tx.exists(&file) {
        return Ok(());
    }
    let contents = String::from_utf8_lossy(&tx.read(&file)?).into_owned();
    let mut files = vec![file];
    if let Some(value) = contents
        .lines()
        .find_map(|s| s.strip_prefix("PresetPath="))
        .filter(|s| !s.trim().is_empty())
    {
        files.push(std::path::absolute(dir.join(value.trim()))?)
    }
    for target in files {
        if let Ok(rel) = tx.relative(&target)
            && tx.is_file(&target)
            && !was_added(manifest, &rel)
        {
            tx.track_before_write(manifest, &target, &json!({"kind":"config"}), None)?;
        }
    }
    Ok(())
}

pub(super) struct Instance<'a> {
    pub dir: &'a Path,
    pub api: &'a str,
    pub bits: u32,
    pub game: bool,
}

pub(super) fn install_at(
    tx: &mut Transaction,
    manifest: &mut Value,
    config: &Value,
    instance: Instance<'_>,
    log: &mut dyn FnMut(Value),
) -> Result<PathBuf> {
    let Instance {
        dir,
        api,
        bits,
        game,
    } = instance;
    let source = &config["source"]["feeder"]["vulkanLayerDir"];
    let path = Path::new(text(source)).join(format!("ReShade{bits}.dll"));
    let direct = source.is_string() && path.is_file();
    let hook = hook_for_api(
        api,
        if direct && game {
            text(&config["reshadeProxy"])
        } else {
            ""
        },
    );
    let target = child(dir, hook)?;
    let existing = tx.effective(&target);
    if let Some(file) = existing.as_ref() {
        let version = Version::open(file);
        let supported = addon(file, &version);
        if game && !supported && !version.mentions("ReShade") {
            return Err(conflict(&tx.relative(&target)?, Some(file)));
        }
        if !direct && supported && bitness(file, false).is_none_or(|b| b == bits) {
            log(
                json!({"code":"reshadeAlreadyThere","params":{"version":version.number(),"file":hook,"kind":"proxy","addonSupport":true}}),
            );
            return Ok(target);
        }
    }
    if !direct {
        return Err(runtime::Missing::new(vec!["runtime:reshade".into()], vec![]).into());
    }
    ensure!(
        bitness(&path, false) == Some(bits) && addon(&path, &Version::open(&path)),
        fail("errReShadeArchitecture")
    );
    if game {
        backup_config(tx, manifest, dir)?
    }
    tx.copy_tracked(manifest, &path, &target, &json!({"kind":"reshade"}))?;
    if game {
        manifest["reshade"]["installedByUs"] =
            json!(existing.is_none() || was_added(manifest, &tx.relative(&target)?));
        manifest["reshade"]["file"] = json!(hook);
    }
    tx.save_manifest(manifest)?;
    log(
        json!({"code":"reshadeInstalled","params":{"version":Version::open(&path).number(),"file":hook,"bitness":bits}}),
    );
    Ok(target)
}

pub(super) fn classic(
    tx: &mut Transaction,
    manifest: &mut Value,
    config: &Value,
    dir: &Path,
    bits: u32,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    let before = inspect_reshade(tx, dir);
    let api = text(&config["api"]);
    let setup = Path::new(text(&config["reshadeSetup"]));
    let setup_version = setup
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(version_string);
    let newer = before["installed"] == true
        && newer_than(setup_version.unwrap_or_default(), text(&before["version"]));
    manifest["reshade"]["file"] = before["file"].clone();
    let fresh = config["installReShade"] == true
        && (before["installed"] != true
            || (before["kind"] == "proxy" && before["addonSupport"] != true));
    if fresh {
        install_at(
            tx,
            manifest,
            config,
            Instance {
                dir,
                api,
                bits,
                game: true,
            },
            log,
        )?;
    } else if newer
        && config["upgradeReShade"] == true
        && matches!(text(&before["kind"]), "asi" | "proxy")
    {
        // The runtime pack contains the same add-on build as Setup. Update
        // only the original entry point, including existing ASI loaders.
        let source = Path::new(text(&config["source"]["feeder"]["vulkanLayerDir"]))
            .join(format!("ReShade{bits}.dll"));
        if !source.is_file() {
            log(json!({"code":"reshadeSetupMissing","params":{}}));
            return Ok(());
        }
        ensure!(
            bitness(&source, false) == Some(bits) && addon(&source, &Version::open(&source)),
            fail("errReShadeArchitecture")
        );
        let dest = child(dir, text(&before["file"]))?;
        let after = Version::open(&source).number();
        backup_config(tx, manifest, dir)?;
        tx.copy_tracked(
            manifest,
            &source,
            &dest,
            &json!({"kind":"reshade","oldVersion":before["version"],"newVersion":after}),
        )?;
        let code = if before["kind"] == "asi" {
            "asiUpgraded"
        } else {
            "proxyUpgraded"
        };
        log(json!({"code":code,"params":{"from":before["version"],"to":after}}));
    } else if before["installed"] == true {
        let mut params = before.clone();
        params.as_object_mut().unwrap().shift_remove("installed");
        log(json!({"code":"reshadeAlreadyThere","params":params}));
        if newer {
            log(json!({"code":"reshadeNewerAvailable","params":{"version":setup_version}}))
        }
    }
    Ok(())
}
