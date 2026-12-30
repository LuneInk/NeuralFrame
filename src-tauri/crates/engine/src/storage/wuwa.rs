//! Wuthering Waves keeps launcher resources and RTXManager-owned files
//! separate from NeuralFrame's adjacent files and independent backup sets.
mod configure;
pub use configure::configure;
mod ownership;
mod preview;
mod resources;
mod restore;
use super::{
    journal::{self, JournalError, child, key},
    sha256,
    transaction::{Transaction, original_path},
};
use crate::{components, hardware::enhanced::ini, library::version::Version, pe::Pe};
use anyhow::{Context, Result};
pub use preview::{check_preview, protected_component_files};
pub use resources::{DirectoryLock, lock_directory, lock_game};
pub(super) use restore::prepare_restore;
pub use restore::{is_shared_config, restore_manifest, restore_shared_config};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

pub const CLIENT: &str = "Client/Binaries/Win64/Client-Win64-Shipping.exe";

/// Numeric values use MFG Unlocker's settings ABI, independent of RenoDX.
pub fn neural_settings(tier: &str) -> Value {
    let full = matches!(tier, "full" | "rtx40_desktop" | "rtx50_desktop");
    let profile = &crate::hardware::PROFILES[if full {
        "rtx40_desktop"
    } else {
        "rtx40_laptop"
    }];
    json!({
        "dlss5DefaultsVersion":3,"dlss5HookStage":2,
        "dlss5ResolutionScale":(profile["nrResolutionScale"].as_f64().unwrap_or(0.75)*100.).round() as u32,
        "dlss5ResolutionScaleAuto":false,"dlss5PassCount":profile["nrPasses"],
        "dlss5UpsampleFilter":3,"dlss5CharacterMask":false,"dlss5UiCorrection":1,
        "dlss5OverallIntensity":1,"dlss5Model":0,"dlss5Preset":0,
        "dlss5StructureIntensity":1,"dlss5ToneIntensity":1,"dlss5CharacterIntensity":-1,
        "dlss5ColorStrength":1,"dlss5BlendStrength":1,"dlss5Boost":false,
        "dlss5AdaptiveExposure":false,"dlss5CompareSplitView":false,"dlss5DebugView":0
    })
}
const INDEX: &str = "LocalGameResources.json";
const PROXY: &str = "version.dll";
const CONTROL: &str = "RTXMFG-Universal.json";
const MOD_CONTROL: &str = "MFG-Unlocker/RTXMFG-Universal.json";
const UI: &str = "RTX40MFG-UI.ini";
const MOD_UI: &str = "MFG-Unlocker/RTX40MFG-UI.ini";
const ENGINE_RECEIPT: &str = ".rtx-fg-v3/install.json";
const MODEL: &str = "nvngx_dlssnr.dll";
const MODEL_RECEIPT: &str = ".rtx-fg-nr/ownership.json";
const MODEL_ORIGINAL: &str = ".rtx-fg-nr/original.dll";
const SIGNED: [&str; 3] = [
    "e476ce87b215bc987c5ca0dddcd5b4e3ca4fd05c764a6c446863e04fceba8e83",
    "a6b51a6fff2035acfe902c817ca32c7f93e1635c9efb04804c5b2e6bf588d129",
    "e0fd9fa55d08b2dc62a3ea95f5149dd4d57fbac3e00eb9293e8b83c9fbf16f34",
];

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn fail(message: impl Into<String>) -> anyhow::Error {
    JournalError::Rejected("errWutheringWaves", message.into()).into()
}

pub fn game_root(dir: &Path, exe: &Path) -> Option<PathBuf> {
    game_root_from(dir, [Some(exe)])
}

/// A partial update can make the recorded client unscannable while a
/// different launcher is still detected. Accept either source of evidence.
pub(crate) fn game_root_from<'a>(
    dir: &Path,
    executables: impl IntoIterator<Item = Option<&'a Path>>,
) -> Option<PathBuf> {
    let suffix = format!("/{}", CLIENT.to_ascii_lowercase());
    let inferred = executables.into_iter().flatten().filter_map(|exe| {
        if !key(exe).replace('\\', "/").ends_with(&suffix) {
            return None;
        }
        exe.ancestors().nth(4).map(Path::to_owned)
    });
    [dir.to_owned(), dir.join("Wuthering Waves Game")]
        .into_iter()
        .chain(inferred)
        .find(|root| root.join("Wuthering Waves.exe").is_file() && root.join(CLIENT).is_file())
}

pub fn inspect_native_stack(root: &Path) -> Value {
    let Ok(index) = child(root, INDEX) else {
        return json!({"indexAvailable":false});
    };
    if !index.exists() {
        return json!({"indexAvailable":false,"indexMissing":true});
    }
    let Ok(data) = fs::read_to_string(&index) else {
        return json!({"indexAvailable":false});
    };
    let Ok(list) = serde_json::from_str::<Value>(data.trim_start_matches('\u{feff}')) else {
        return json!({"indexAvailable":false});
    };
    if rows(&list["resource"]).is_empty() {
        return json!({"indexAvailable":false});
    }
    let mut result = json!({"indexAvailable":true});
    for item in rows(&list["resource"]) {
        let rel = text(&item["dest"]);
        let name = rel.replace('\\', "/").to_ascii_lowercase();
        if name.split('/').any(|seg| seg == "win32") {
            continue;
        }
        let leaf = name.rsplit('/').next().unwrap_or("");
        let field = match leaf {
            "nvngx_dlss.dll" => "sr",
            "nvngx_dlssg.dll" => "fg",
            "sl.interposer.dll" | "sl.common.dll" => "streamline",
            _ => continue,
        };
        if result.get(field).is_some() && leaf != "sl.interposer.dll" {
            continue;
        }
        let Ok(path) = child(root, rel) else {
            return json!({"indexAvailable":false});
        };
        if path.is_file()
            && Pe::open(&path)
                .ok()
                .flatten()
                .and_then(|pe| pe.bitness(false, false))
                != Some(32)
        {
            result[field] = json!({"rel":rel,"version":Version::open(&path).number()});
        }
    }
    result
}

fn identify_engine(hash: &str, manifest: &Value, user_data: Option<&Path>) -> Option<Value> {
    identify_with_catalog(
        hash,
        manifest,
        user_data,
        &crate::hardware::models::UNLOCKERS["asiPlugin"],
    )
}

fn identify_with_catalog(
    hash: &str,
    manifest: &Value,
    user_data: Option<&Path>,
    legacy: &Value,
) -> Option<Value> {
    let mut engine = components::engine_info("mfg-universal", hash);
    if engine["verified"] != true
        && let Some(profile) = user_data
    {
        let index = components::patches::Index::read(profile);
        engine = components::info("mfg-universal", index.engine("mfg-universal", hash));
    }
    if hash == SIGNED[2] {
        let known = rows(&components::engines()["mfg-universal"]["versions"])
            .iter()
            .find(|e| e["version"] == "1.7.2")?;
        engine = json!({"verified":true,"compatible":true,"recommended":false,"version":known["version"],"capabilities":known["capabilities"]});
    }
    if engine["verified"] != true {
        let newer = hash == SIGNED[1];
        if hash != SIGNED[0] && !newer && legacy["sha256"] != hash {
            return None;
        }
        engine = json!({"verified":true,"compatible":true,"version":if newer {"1.7.1.177"} else if hash == SIGNED[0] {"1.7.0.1145"} else {text(&legacy["version"])},
            "recommended":false,"capabilities":{"neuralStrengths":true,"neuralPresets":newer,
                "dx11NeuralRendering":newer,"diagnosticLogging":newer}});
    }
    engine["sha256"] = json!(hash);
    engine["packageId"] =
        if manifest["route"] == "wuwa-proxy" && manifest["mfgLoader"]["sha256"] == hash {
            manifest["mfgLoader"]["packageId"].clone()
        } else {
            Value::Null
        };
    Some(engine)
}

pub fn matches_standalone_engine(engine: &Value, user_data: Option<&Path>) -> bool {
    matches_with_catalog(
        engine,
        user_data,
        &crate::hardware::models::UNLOCKERS["asiPlugin"],
    )
}

pub(crate) fn matches_with_catalog(
    engine: &Value,
    user_data: Option<&Path>,
    legacy: &Value,
) -> bool {
    static VERSION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^1\.[78]\.(?:0|[1-9][0-9]*)(?:\.[0-9]+)?$").unwrap()
    });
    let version = text(&engine["version"]);
    engine["component"] == "mfg-universal"
        && engine["verified"] == true
        && engine["compatible"] == true
        && journal::valid_hash(&engine["sha256"])
        && VERSION.is_match(version)
        && identify_with_catalog(text(&engine["sha256"]), &Value::Null, user_data, legacy)
            .is_some_and(|known| {
                known["compatible"] == true
                    && (known["version"] == version
                        || known["version"]
                            == version.split('.').take(3).collect::<Vec<_>>().join("."))
            })
}

fn resolve_config(
    bin: &Path,
    modern: bool,
    root: &'static str,
    nested: &'static str,
) -> Option<(&'static str, Option<&'static str>, bool)> {
    let (preferred, other) = if modern {
        (nested, root)
    } else {
        (root, nested)
    };
    let present = child(bin, preferred).ok()?.is_file();
    let legacy = child(bin, other).ok()?.is_file();
    if !present && legacy {
        Some((other, None, true))
    } else {
        Some((preferred, (present && legacy).then_some(other), false))
    }
}

fn frame_mode(settings: &Value) -> &'static str {
    if settings["followGame"] == true {
        "follow"
    } else if settings["mode"] == "dynamic" {
        "dynamic"
    } else {
        match settings["multiplier"].as_u64() {
            Some(2) => "x2",
            Some(3) => "x3",
            Some(4) => "x4",
            Some(5) => "x5",
            Some(6) => "x6",
            _ => "off",
        }
    }
}

fn read_control(path: &Path) -> Result<Value> {
    if !path.try_exists()? {
        return Ok(json!({"followGame":true,"mode":"follow","multiplier":1}));
    }
    if !path.is_file() || path.metadata()?.len() > 4096 {
        return Err(fail("无法读取现有的 RTXMFG 配置。"));
    }
    let data = fs::read_to_string(path)?;
    serde_json::from_str::<Value>(data.trim_start_matches('\u{feff}'))
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| fail("无法读取现有的 RTXMFG 配置。"))
}

fn advanced(settings: &Value, logging: bool) -> Value {
    let pick = |key: &str, default: Value| {
        settings
            .get(key)
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or(default)
    };
    json!({"model":pick("dlss5Model",json!(0)),"structure":pick("dlss5StructureIntensity",json!(1)),
        "tone":pick("dlss5ToneIntensity",json!(1)),"characterMask":pick("dlss5CharacterMask",json!(true)),
        "character":pick("dlss5CharacterIntensity",json!(-1)),"diagnosticLogging":logging})
}

pub fn inspect_proxy(bin: &Path, manifest: &Value, user_data: Option<&Path>) -> Value {
    inspect_proxy_with_catalog(
        bin,
        manifest,
        user_data,
        &crate::hardware::models::UNLOCKERS["asiPlugin"],
    )
}

pub(crate) fn inspect_proxy_with_catalog(
    bin: &Path,
    manifest: &Value,
    user_data: Option<&Path>,
    legacy: &Value,
) -> Value {
    let inspect = || -> Option<Value> {
        let hash = sha256(&child(bin, PROXY).ok()?).ok()?;
        let engine = identify_with_catalog(&hash, manifest, user_data, legacy)?;
        let modern = engine["capabilities"]["modFolder"] == true;
        let (rel, conflict, pending) = resolve_config(bin, modern, CONTROL, MOD_CONTROL)?;
        let (ui, _, _) = resolve_config(bin, modern, UI, MOD_UI)?;
        let settings = read_control(&child(bin, rel).ok()?).ok()?;
        let logging = if engine["capabilities"]["diagnosticLogging"] == true {
            let path = child(bin, ui).ok()?;
            if path.is_file() && path.metadata().ok()?.len() > 65536 {
                return None;
            }
            ini::get(&ini::read(&path), "Diagnostics", "Logging") == Some("1")
        } else {
            false
        };
        let mode = frame_mode(&settings);
        let multiplier = if mode.starts_with('x') {
            settings["multiplier"].clone()
        } else {
            Value::Null
        };
        let mut mfg = json!({"installed":true,"backend":"wuwa-proxy","backendName":format!("MFG Unlocker {} · version.dll",text(&engine["version"])),
            "version":engine["version"],"packageId":engine["packageId"],"engine":engine,"controlRel":rel,
            "advanced":advanced(&settings,logging),"mode":mode,"multiplier":multiplier,"settings":settings});
        if let Some(other) = conflict {
            mfg["legacyControlConflict"] = json!(other);
        }
        if pending {
            mfg["pendingConfigMigration"] = json!(true);
        }
        Some(json!({"nr":settings["dlss5"]==true,"mfg":mfg}))
    };
    inspect().unwrap_or(Value::Null)
}
