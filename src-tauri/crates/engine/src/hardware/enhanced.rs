//! Diagnostics and deployment of Neural Rendering and Frame Generation.
//! Pure status APIs take the trusted game scan as input to avoid a second walk.
mod apply;
mod checks;
pub mod control;
mod dlssg;
mod hooks;
pub mod ini;
pub mod logs;
pub mod mfg;
pub mod neural;
pub mod optional;
mod ownership;
mod shared;
mod status;
#[cfg(test)]
mod tests;
pub(crate) use apply::budget_changed;
pub use apply::{apply_mfg, apply_neural, find_game_model};
pub use dlssg::inspect_dlssg_binary;
pub use hooks::{addon_layer, layer_info, prepare_reshade_host, select_safe_reshade_hook};
pub use optional::install_optional;
pub(crate) use ownership::Layer;
pub use ownership::{assert_owned_files, check_model};
pub use shared::{is_shared_config, restore_shared_config};
pub use status::{saved_preset, saved_profile, stacks as saved_runtime_stacks, status};

use anyhow::{Result, bail};
use serde_json::Value;
use std::path::Path;

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn file(value: &Value) -> Option<&Path> {
    value.as_str().filter(|s| !s.is_empty()).map(Path::new)
}
fn same(left: &str, right: &str) -> bool {
    left.replace('/', "\\").to_lowercase() == right.replace('/', "\\").to_lowercase()
}
fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn version_numbers(version: &str) -> Option<[u64; 4]> {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"([0-9]+)\.([0-9]+)\.([0-9]+)(?:\.([0-9]+))?").unwrap()
    });
    let parts = RE.captures(version)?;
    Some(std::array::from_fn(|i| {
        parts
            .get(i + 1)
            .and_then(|p| p.as_str().parse().ok())
            .unwrap_or_default()
    }))
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    match (version_numbers(left), version_numbers(right)) {
        (Some(a), Some(b)) => a.cmp(&b),
        _ => std::cmp::Ordering::Equal,
    }
}

fn component_route(route: &str) -> bool {
    matches!(
        route,
        "anr"
            | "anr-addon"
            | "sm86"
            | "sm86-delta"
            | "xemfg"
            | "xemfg-optiscaler"
            | "optifg"
            | "mfg-scene-feed"
    )
}

pub fn inspect(operation: &str, data: &Value) -> Result<Value> {
    use crate::library::foreign;
    use serde_json::json;
    let root = Path::new(string(&data["gameDir"]));
    let exe = file(&data["exeDir"]);
    // This dispatcher is the Node reference adapter. Only its read-only
    // diagnostics may use a caller-supplied legacy catalog entry. The desktop,
    // combined status and all file mutations always use the embedded catalog.
    let legacy = data
        .get("legacyAsi")
        .unwrap_or(&super::models::UNLOCKERS["asiPlugin"]);
    match operation {
        "previewNeural" | "previewMfg" | "previewEarlyLoad" | "previewOptional" => {
            preview(root, operation, data)
        }
        "combinedStatus" => status(root, &data["scan"], &data["options"]),
        "optionalStatus" => optional::inspect(root, &data["manifest"], file(&data["userDataDir"])),
        "coExecution" => checks::Checks {
            scan: &data["scan"],
            neural: &data["neural"],
            mfg: &data["mfg"],
            hardware: &data["hardware"],
            profile: data["hardwareProfile"].as_str().unwrap_or("rtx40_laptop"),
            tier: data["resourceTier"].as_str(),
            protected: data["launcherProtected"] == true,
        }
        .evaluate(root, &manifest(root)?),
        "foreign" => Ok(foreign::inspect_at(
            root,
            &data["scan"],
            data["hasOwnManifest"] == true,
            file(&data["localAppData"]),
        )),
        "customDlls" => Ok(Value::Array(foreign::rhi_custom_dlls(
            root,
            &items(&data["folders"])
                .iter()
                .filter_map(file)
                .map(Path::to_owned)
                .collect::<Vec<_>>(),
            file(&data["localAppData"]),
        ))),
        "earlyLoad" => Ok(foreign::early_load(root, &data["scan"], &data["manifest"])),
        "earlyCandidates" => Ok(json!(foreign::candidates(string(&data["logText"])))),
        "recordedRoot" => Ok(json!(
            file(&data["exePath"]).and_then(|exe| foreign::recorded_root(root, exe))
        )),
        "proxyProduct" => Ok(json!(file(&data["file"]).and_then(foreign::proxy_product))),
        "safeHook" => select_safe_reshade_hook(
            exe.unwrap_or(root),
            string(&data["api"]),
            string(&data["apiLabel"]),
            string(&data["requestedProxy"]),
            None,
        ),
        "addonLayer" => Ok(json!(addon_layer(
            Path::new(string(&data["file"])),
            data["bitness"].as_u64().unwrap_or_default() as u32,
            data.get("layer"),
            None
        ))),
        "mfgGpu" => Ok(mfg::gpu_with_catalog(
            data,
            &data["standaloneEngine"],
            legacy,
        )),
        "mfgStatus" => mfg::status_with_catalog(root, &data["scan"], &data["options"], legacy),
        "mfgConfig" => Ok(mfg::current(exe.unwrap_or(Path::new("")))),
        "mfgTarget" => mfg::classic_target(
            &data["target"],
            &data["manifest"],
            string(&data["requested"]),
            data["prepareDlssg"] == true,
        ),
        "neuralStatus" => {
            neural::status_with_catalog(root, &data["scan"], &data["options"], legacy)
        }
        "neuralLogs" => Ok(logs::neural(root, exe)),
        "mfgLogs" => Ok(logs::mfg(root, exe)),
        "dlssg" => Ok(inspect_dlssg_binary(Path::new(string(&data["filePath"])))),
        "conflicts" => Ok(Value::Array(dlssg::conflicts(
            Path::new(string(&data["gameDir"])),
            Path::new(string(&data["exeDir"])),
            &data["scan"],
            &data["primary"],
        ))),
        _ => bail!("未知的增强图形操作"),
    }
}

/// Read-only adapter for comparing transactions with the reference preview.
/// This binding has no switch for executing or committing a deployment.
fn preview(root: &Path, operation: &str, data: &Value) -> Result<Value> {
    use crate::storage::transaction::{BACKUP, Transaction};
    use serde_json::json;
    let mut tx = Transaction::begin(root, true)?;
    let mut receipt = Value::Null;
    let scan = &data["scan"];
    let options = &data["options"];
    let mut events = vec![];
    let mut log = |event| events.push(event);
    let result = match operation {
        "previewNeural" => apply_neural(&mut tx, scan, &mut receipt, options, &mut log),
        "previewMfg" => apply_mfg(&mut tx, scan, &mut receipt, options, &mut log),
        "previewOptional" => install_optional(&mut tx, scan, &mut receipt, options, &mut log),
        _ => crate::library::foreign::apply_early_load(&mut tx),
    };
    let result = match result {
        Ok(result) => result,
        Err(error) => return Ok(json!({"error":crate::review::response(&error)})),
    };
    let mut hashes = json!({});
    for row in tx.changes()? {
        if row["directory"] == true {
            continue;
        }
        let Some(path) = file(&row["path"]) else {
            continue;
        };
        // Registrations outside the game (for example the per-game Delta
        // cache) are validated by their participant and carry no game rel.
        if !path.starts_with(root) {
            continue;
        }
        let rel = tx.relative(path)?;
        if rel
            .split(['\\', '/'])
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case(BACKUP))
        {
            continue;
        }
        hashes[rel] = row["after"]["sha256"].clone();
    }
    Ok(json!({"result":result,"events":events,"manifest":tx.active_manifest()?,"hashes":hashes}))
}

fn manifest(root: &Path) -> Result<Value> {
    let path = crate::storage::checked_child(root, crate::storage::transaction::MANIFEST)?;
    if !path.exists() {
        return Ok(Value::Null);
    }
    let value: Value = serde_json::from_slice(&std::fs::read(path)?)?;
    anyhow::ensure!(value["version"] == 1, "errBackupInvalid");
    Ok(value)
}
