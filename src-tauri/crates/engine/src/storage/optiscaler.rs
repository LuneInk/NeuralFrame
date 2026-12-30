//! OptiScaler installation evidence. A receipt or a PE name alone never
//! establishes ownership. Match the exact pinned host and companion files.
mod cache;
mod catalog;
pub mod devices;
mod install;
pub use install::{check_conflicts, install, update};
mod policy;
mod target;
pub use target::assert_neural_target;
pub mod shared;
use super::{journal::child, sha256, transaction::Transaction};
use crate::{
    hardware::models,
    library::{inspection::hosts::Config, version::Version},
    pe::Pe,
    runtime,
};
use anyhow::Result;
pub use cache::{validate_payload, verify_cache};
pub(crate) use catalog::CONTROLS;
pub use catalog::{build, cached, library_archive, release_for, releases};
pub use policy::{available_builds, checked_release, resolve_version};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn fields(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}

pub fn hook_for(api: &str) -> &'static str {
    if api == "vulkan" {
        "winmm.dll"
    } else {
        "dxgi.dll"
    }
}

fn matches(file: &Path, entry: &Value) -> bool {
    file.symlink_metadata()
        .is_ok_and(|info| info.is_file() && entry["size"] == info.len())
        && sha256(file).is_ok_and(|hash| entry["sha256"] == hash)
}

fn verified_host(
    exe: &Path,
    api: &str,
    receipt: &Value,
    tx: Option<&Transaction>,
) -> Option<(Config, &'static Value)> {
    let dir = exe.parent()?;
    let physical = |file: &Path| match tx {
        Some(tx) => tx.effective(file),
        None => Some(file.to_owned()),
    };
    let hook = text(&receipt["hook"]).to_ascii_lowercase();
    if !matches!(hook.as_str(), "dxgi.dll" | "winmm.dll")
        || (!api.is_empty() && hook != hook_for(api))
    {
        return None;
    }
    let host = physical(&child(dir, &hook).ok()?)?;
    let version = text(&receipt["version"]);
    let release = releases()
        .iter()
        .find(|r| (version.is_empty() || r["version"] == version) && matches(&host, &r["host"]))?;
    for file in rows(&release["layout"]["streamline"]["files"]) {
        if !matches(&physical(&child(dir, text(&file["path"])).ok()?)?, file) {
            return None;
        }
    }
    let forwarder = child(dir, "nvngx.dll_dlssnr.dll").ok()?;
    if let Some(item) = release.get("forwarder") {
        if !matches(&physical(&forwarder)?, item) {
            return None;
        }
    } else if tx.map_or_else(|| forwarder.exists(), |tx| tx.exists(&forwarder)) {
        return None;
    }
    let path = child(dir, "OptiScaler.ini").ok()?;
    let config = if let Some(tx) = tx {
        let bytes = tx.read(&path).ok()?;
        Config::parse(
            std::str::from_utf8(&bytes)
                .ok()?
                .trim_start_matches('\u{feff}'),
        )?
    } else {
        Config::load(&path)?
    };
    let keys = json!({"dlssnr":["enabled"],"processfilter":["targetprocessname","processexclusionlist"],
        "inputs":["enabledlssinputs","enablexessinputs","enableffxinputs","useffxinputs",
        "enablefsr2inputs","usefsr2inputs","enablefsr3inputs","usefsr3inputs","usefsr2dx11inputs","usefsr2vulkaninputs"],
        "upscalers":["dx11upscaler","vulkanupscaler"]});
    if !config.unambiguous(&keys)
        || ![
            "DlssNr",
            "Upscalers",
            "FrameGen",
            "ProcessFilter",
            "Plugins",
        ]
        .iter()
        .any(|s| config.has_section(s))
        || !config.accepts(exe, false)
    {
        return None;
    }
    Some((config, release))
}

fn host(exe: &Path, api: &str, receipt: &Value) -> Option<Config> {
    let (config, _) = verified_host(exe, api, receipt, None)?;
    let dir = exe.parent()?;
    if let Some(value) = config.get("DlssNr", "Enabled") {
        match value.to_ascii_lowercase().as_str() {
            "false" | "auto" | "0" => (),
            "true" => {
                let file = child(dir, "nvngx_dlssnr.dll").ok()?;
                if Pe::open(&file).ok()??.bitness(true, false) != Some(64)
                    || !Version::open(&file).matches_nvidia("nr")
                    || models::inspect(&file, false)["valid"] != true
                {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(config)
}

pub(crate) fn normalize_value(raw: &str, choices: &Value) -> String {
    let mut value = raw.to_ascii_lowercase();
    let options = rows(choices);
    if options.iter().any(|v| v == "true") {
        if value == "1" {
            value = "true".into();
        }
        if value == "0" {
            value = "false".into();
        }
    } else if !value.starts_with(['+', '.'])
        && !value.ends_with('.')
        && !value.contains(['e', 'E'])
        && let Ok(number) = value.parse::<f64>()
    {
        value = if number == 0.0 {
            "0".to_owned()
        } else {
            number.to_string()
        };
    }
    if options.iter().any(|v| v == &value) {
        value
    } else {
        "custom".into()
    }
}

fn fields_for(enabled: &Value) -> Value {
    let mut options = CONTROLS["fields"].clone();
    if enabled["passes"] == true {
        for n in [2, 3] {
            for (key, value) in fields(&CONTROLS["passOptions"]) {
                options[format!("Pass{n}{key}")] = value.clone();
            }
        }
    }
    options
}

pub fn valid_change(change: &Value, version: &str) -> bool {
    let Some(meta) = build(version) else {
        return false;
    };
    let enabled = &meta["capabilities"];
    if enabled["controls"] != true
        || change["version"] != version
        || !change.as_object().is_some_and(|m| m.len() == 2)
    {
        return false;
    }
    let options = fields_for(enabled);
    change["values"].as_object().is_some_and(|m| {
        !m.is_empty()
            && m.iter().all(|(name, value)| {
                rows(&options[name]).contains(value)
                    || (enabled["acceleration"] == true
                        && rows(&CONTROLS["accelerationFields"][name]).contains(value))
            })
    })
}

fn settings(config: &Config, version: &str, api: &str) -> Option<Value> {
    let enabled = &build(version)?["capabilities"];
    if enabled["controls"] != true {
        return None;
    }
    let options = fields_for(enabled);
    let mut keys = json!({});
    if enabled["passes"] == true {
        keys["upscalers"] = json!(["vulkanupscaler"]);
    }
    keys["dlssnr"] = json!(
        fields(&options)
            .map(|(key, _)| key.to_ascii_lowercase())
            .collect::<Vec<_>>()
    );
    if enabled["acceleration"] == true {
        keys["dlssg"] = json!(
            fields(&CONTROLS["accelerationFields"])
                .map(|(key, _)| key.to_ascii_lowercase())
                .collect::<Vec<_>>()
        );
    }
    if !config.unambiguous(&keys) {
        return None;
    }
    let mut values = json!({});
    for (name, choices) in fields(&options) {
        let raw = config.get("DLSSNR", name).unwrap_or("auto");
        values[name] = json!(normalize_value(raw, choices));
    }
    if enabled["acceleration"] == true {
        for (name, choices) in fields(&CONTROLS["accelerationFields"]) {
            let raw = config.get("DLSSG", name).unwrap_or("auto");
            values[name] = if raw.eq_ignore_ascii_case("auto") {
                json!("auto")
            } else {
                rows(choices)
                    .iter()
                    .find(|v| text(v).eq_ignore_ascii_case(raw))
                    .cloned()
                    .unwrap_or(json!("custom"))
            };
        }
    }
    let native = api == "vulkan"
        && !config
            .get("Upscalers", "VulkanUpscaler")
            .is_some_and(|v| v.to_ascii_lowercase().ends_with("_12"));
    Some(json!({"settings":values,"nativeVulkan":native}))
}

fn missing_acceleration(dir: &Path, version: &str, values: &Value) -> Vec<String> {
    if !build(version).is_some_and(|b| b["capabilities"]["acceleration"] == true) {
        return vec![];
    }
    let Some(pack) = rows(&runtime::catalog()["packs"])
        .iter()
        .find(|p| p["id"] == "sm86-043-bugfix2-stock")
    else {
        return vec![];
    };
    let mut missing = Vec::new();
    for (field, group) in [("AmpereMfgSrMode", "sr"), ("AmpereMfgRrMode", "rr")] {
        if matches!(text(&values[field]), "" | "auto" | "Off" | "custom") {
            continue;
        }
        let prefix = format!("dlssg_sm86/{group}/");
        let files: Vec<_> = rows(&pack["files"])
            .iter()
            .filter(|item| text(&item["archivePath"]).starts_with(&prefix))
            .collect();
        if files.len() != 2
            || files.iter().any(|item| {
                let path = format!("OptiScaler/dlssg_sm86/{}", text(&item["archivePath"]));
                !child(dir, &path).is_ok_and(|file| {
                    file.symlink_metadata()
                        .is_ok_and(|info| info.is_file() && item["size"] == info.len())
                })
            })
        {
            missing.push(field.to_owned());
        }
    }
    missing
}

pub fn inspect(root: &Path, exe: &Path, manifest: &Value) -> Result<Value> {
    let mut receipt = manifest["optiscaler"].clone();
    if !receipt.is_object() {
        return Ok(Value::Null);
    }
    let api = text(&manifest["game"]["api"]);
    let config = if exe.starts_with(root)
        && Pe::open(exe)
            .ok()
            .flatten()
            .and_then(|pe| pe.bitness(false, true))
            == Some(64)
    {
        host(exe, api, &receipt)
    } else {
        None
    };
    receipt["installed"] = json!(config.is_some());
    if let Some(config) = config {
        let version = text(&receipt["version"]).to_string();
        if let Some(controls) = settings(&config, &version, api) {
            for (name, value) in fields(&controls) {
                receipt[name] = value.clone();
            }
        }
        if let Some(dir) = exe.parent() {
            let missing = missing_acceleration(dir, &version, &receipt["settings"]);
            if !missing.is_empty() {
                receipt["missingAcceleration"] = json!(missing);
            }
        }
    }
    Ok(receipt)
}

/// Editable SM86 settings are not evidence that a retired installation is
/// still present, even if reset to factory defaults after the restore.
pub fn preserve_tuned_config(
    tx: &Transaction,
    manifest: &mut Value,
    checking_archive: bool,
) -> Result<()> {
    let Some(release) = releases()
        .iter()
        .find(|r| r["version"] == manifest["optiscaler"]["version"])
    else {
        return Ok(());
    };
    let Some(item) = rows(&release["layout"]["files"])
        .iter()
        .find(|item| text(&item["path"]).ends_with("/dlssg_sm86.ini"))
    else {
        return Ok(());
    };
    let exe = tx.safe(text(&manifest["game"]["exe"]))?;
    let dir = exe.parent().unwrap_or(tx.root());
    let file = child(dir, text(&item["path"]))?;
    let rel = tx.relative(&file)?;
    if !checking_archive && (!tx.exists(&file) || item["sha256"] == tx.digest(&file)?) {
        return Ok(());
    }
    if let Some(list) = manifest["added"].as_array_mut() {
        list.retain(|name| *name != rel);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_builds_have_a_complete_release_identity() {
        assert_eq!(releases().len(), 14);
        assert_eq!(release_for("unknown")["version"], "0.2.0-patch1");
        for item in releases() {
            assert_eq!(text(&item["sha256"]).len(), 64);
            assert_eq!(text(&item["host"]["sha256"]).len(), 64);
            assert!(build(text(&item["version"])).is_some());
        }
    }
    #[test]
    fn settings_do_not_erase_custom_values_or_merge_distributions() {
        let cfg=Config::parse("[DLSSNR]\nRunBeforeSR=1\nWorkingScale=0.500\nPasses=2\nPass2Transfer=4\nIntensity=0.83\n[DLSSG]\nAmpereMfgSrMode=m-int8\n[Upscalers]\nVulkanUpscaler=dlss_12").unwrap();
        let status = settings(&cfg, "0.10.17", "vulkan").unwrap();
        assert_eq!(status["nativeVulkan"], false);
        let values = &status["settings"];
        assert_eq!(values["RunBeforeSR"], "true");
        assert_eq!(values["WorkingScale"], "0.5");
        assert_eq!(values["Pass2Transfer"], "4");
        assert_eq!(values["Intensity"], "custom");
        assert_eq!(values["AmpereMfgSrMode"], "M-INT8");
        let other = settings(&cfg, "0.10.16+rtxfg", "vulkan").unwrap();
        assert!(other["settings"].get("AmpereMfgSrMode").is_none());
        let ambiguous = Config::parse("[DLSSNR]\nPasses=2\nPasses=1\n").unwrap();
        assert!(settings(&ambiguous, "0.10.17", "dxgi").is_none());
    }
}
