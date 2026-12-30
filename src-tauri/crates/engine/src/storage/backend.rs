//! Route selection and per-backend preferences. Profiles contain only small
//! text configuration files under the game, never executable payloads.
mod install;
#[cfg(test)]
mod tests;
use super::{
    journal::{self, JournalError, child, key},
    optiscaler,
    transaction::{BACKUP, Transaction},
};
use crate::{components, hardware::enhanced::ini, runtime};
use anyhow::{Result, ensure};
pub use install::install;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const COMPONENT_ROUTES: [&str; 8] = [
    "anr",
    "anr-addon",
    "sm86",
    "sm86-delta",
    "xemfg",
    "xemfg-optiscaler",
    "optifg",
    "mfg-scene-feed",
];
const LIMIT: usize = 4 * 1024 * 1024;

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn config_file(path: &Path) -> bool {
    path.extension().is_some_and(|v| {
        matches!(
            v.to_string_lossy().to_ascii_lowercase().as_str(),
            "ini" | "cfg" | "conf" | "txt" | "jsonc"
        )
    })
}
fn profile_path(tx: &Transaction, exe: &Path, api: &str, route: &str) -> Result<PathBuf> {
    ensure!(
        matches!(
            route,
            "native" | "feeder" | "optiscaler" | "renodx" | "encore" | "hud"
        ) || COMPONENT_ROUTES.contains(&route),
        "Invalid route"
    );
    let rel = tx.relative(exe)?;
    let id = components::hash(format!("{}|{}", key(Path::new(&rel)), api));
    Ok(tx.safe(&format!("{BACKUP}/.profiles/{}-{route}.json", &id[..24]))?)
}
fn config_paths(tx: &Transaction, exe: &Path, route: &str) -> Result<Vec<PathBuf>> {
    let dir = exe.parent().ok_or(JournalError::Unsafe)?;
    if route == "encore" {
        return Ok(vec![child(dir, super::encore::CONFIG)?]);
    }
    if route == "optiscaler" {
        return Ok(vec![child(dir, "OptiScaler.ini")?]);
    }
    let reshade = child(dir, "ReShade.ini")?;
    let preset = ini::preset_path(
        dir,
        &tx.read(&reshade)
            .map(|bytes| ini::decode(&bytes))
            .unwrap_or_default(),
    );
    let mut files = vec![
        reshade,
        child(dir, "dlss5-feed.cfg")?,
        child(dir, "host64/ReShade.ini")?,
    ];
    if route == "feeder" {
        files.push(child(dir, "NeuralFrame-Legacy.ini")?);
        files.push(child(dir, "dgVoodoo.conf")?);
        for folder in ["e2driver", "drivers", "driver", "renderers"] {
            files.push(child(dir, &format!("{folder}/dgVoodoo.conf"))?)
        }
    }
    if config_file(&preset) && tx.relative(&preset).is_ok() {
        files.push(preset)
    }
    Ok(files)
}

fn settings_text(
    tx: &Transaction,
    manifest: &Value,
    exe: &Path,
    mut source: String,
) -> Result<String> {
    if !optiscaler::build(text(&manifest["optiscaler"]["version"]))
        .is_some_and(|b| b["capabilities"]["acceleration"] == true)
    {
        return Ok(source);
    }
    let Some(pack) = rows(&runtime::catalog()["packs"])
        .iter()
        .find(|p| p["id"] == "sm86-043-bugfix2-stock")
    else {
        return Ok(source);
    };
    let dir = exe.parent().ok_or(JournalError::Unsafe)?;
    for (field, group) in [("AmpereMfgSrMode", "sr"), ("AmpereMfgRrMode", "rr")] {
        let mode = ini::get(&source, "DLSSG", field).unwrap_or_default();
        if mode.is_empty()
            || mode.eq_ignore_ascii_case("off")
            || !rows(&optiscaler::CONTROLS["accelerationFields"][field])
                .iter()
                .any(|v| text(v).eq_ignore_ascii_case(mode))
        {
            continue;
        }
        let prefix = format!("dlssg_sm86/{group}/");
        for item in rows(&pack["files"])
            .iter()
            .filter(|f| text(&f["archivePath"]).starts_with(&prefix))
        {
            let file = child(
                dir,
                &format!("OptiScaler/dlssg_sm86/{}", text(&item["archivePath"])),
            )?;
            let rel = tx.relative(&file)?;
            if rows(&manifest["added"]).iter().any(|r| r == &rel)
                && manifest["optiscaler"]["fixedFiles"][&rel] == item["sha256"]
            {
                source = ini::edit_field(&source, "DLSSG", field, Some("Off"), &mut Vec::new());
                break;
            }
        }
    }
    Ok(source)
}

pub fn save_profile(tx: &mut Transaction, manifest: &Value) -> Result<()> {
    let route = manifest["route"]
        .as_str()
        .unwrap_or(if manifest["game"]["bitness"] == 32 {
            "feeder"
        } else {
            "native"
        });
    if matches!(
        route,
        "wuwa-proxy" | "xemfg" | "xemfg-optiscaler" | "optifg" | "mfg-scene-feed"
    ) {
        return Ok(());
    }
    let exe = tx.safe(text(&manifest["game"]["exe"]))?;
    let paths = if COMPONENT_ROUTES.contains(&route) || route == "hud" {
        rows(&manifest["graphicsRoute"]["settings"])
            .iter()
            .map(|r| tx.safe(text(r)))
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|f| {
                route != "anr-addon"
                    || !f
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case("optiscaler.ini"))
            })
            .collect()
    } else {
        config_paths(tx, &exe, route)?
    };
    let mut files = json!({});
    for path in paths {
        let rel = tx.relative(&path)?;
        if !tx.is_file(&path)
            || tx
                .effective(&path)
                .is_some_and(|f| f.metadata().is_ok_and(|m| m.len() >= LIMIT as u64))
        {
            continue;
        }
        let bytes = tx.read(&path)?;
        if bytes.len() >= LIMIT {
            continue;
        }
        let value = ini::decode(&bytes);
        files[&rel] = json!(if route == "optiscaler" {
            settings_text(tx, manifest, &exe, value)?
        } else {
            value
        });
    }
    let file = profile_path(tx, &exe, text(&manifest["game"]["api"]), route)?;
    tx.write_json(&file, &json!({"version":1,"files":files}))?;
    Ok(())
}

pub fn load_profile(tx: &Transaction, exe: &Path, api: &str, route: &str) -> Result<Value> {
    let path = profile_path(tx, exe, api, route)?;
    if !tx.exists(&path) {
        return Ok(json!({}));
    }
    let stored = tx.read_json(&path)?;
    ensure!(
        stored["version"] == 1 && stored["files"].is_object(),
        "Invalid backend profile"
    );
    let mut result = json!({});
    for (rel, value) in stored["files"].as_object().into_iter().flatten() {
        let path = tx.safe(rel)?;
        ensure!(
            value
                .as_str()
                .is_some_and(|s| s.encode_utf16().count() <= LIMIT)
                && !rel.to_lowercase().contains("_dlss5_backup"),
            "Invalid backend profile"
        );
        if config_file(&path) {
            result[journal::normalize(rel)?] = value.clone()
        }
    }
    Ok(result)
}
