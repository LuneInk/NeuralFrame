//! Shared Windows hardware probes used by the desktop and inspection workers.
mod adapters;
pub mod enhanced;
pub mod models;
pub mod policy;
pub mod requirements;
pub mod runtime;
mod system;
mod telemetry;
mod video;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub static PROFILES: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../src/core/hardware-profiles.json"))
        .expect("embedded hardware profile catalog")
});

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn windows_build() -> Option<u32> {
    system::registry().0
}

pub fn faulting_consumer(sha256: &str) -> bool {
    static FAULTS: std::sync::LazyLock<Value> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../../src/core/renodx-faults.json"))
            .expect("embedded RenoDX versions")
    });
    FAULTS.get(sha256.to_ascii_lowercase()).is_some()
}

fn driver_rows(output: &str) -> Vec<(&str, &str)> {
    output
        .trim()
        .lines()
        .filter_map(|line| {
            let mut cols = line.split(',').map(str::trim);
            Some((cols.next()?, cols.next()?))
        })
        .collect()
}
fn driver_names(rows: &[(&str, &str)]) -> String {
    rows.iter()
        .map(|(name, driver)| format!("{name} - {driver}"))
        .collect::<Vec<_>>()
        .join(", ")
}
pub fn diagnostic_drivers() -> Option<String> {
    video::smi(false).map(|out| driver_names(&driver_rows(&out)))
}
pub fn gpu_info() -> Vec<(String, String)> {
    let Some(out) = video::smi(false) else {
        return vec![];
    };
    driver_rows(&out)
        .into_iter()
        .map(|(name, driver)| (name.to_owned(), driver.to_owned()))
        .collect()
}
pub fn missing_vc(bits: u32, folder: &Path, extra: &[&str]) -> Vec<String> {
    let Some(root) = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
    else {
        return vec![];
    };
    let report = system::inspect_extra(Some(&root), Some(folder), bits, extra);
    report
        .missing
        .into_iter()
        .chain(report.wrong)
        .map(str::to_owned)
        .collect()
}
fn driver_warning(output: &str, consumer: &str, acknowledged: &Value) -> Value {
    if !faulting_consumer(consumer) {
        return json!({"fault":false});
    }
    let rows = driver_rows(output);
    let fault=rows.iter().any(|&(name,driver)|{
        let mut parts=driver.split('.').map(|part|part.parse::<u32>().ok());
        matches!((parts.next(),parts.next()),(Some(Some(major)),Some(Some(minor))) if major.saturating_mul(100).saturating_add(minor)>=61664)
            && adapters::has!(name,r"nvidia|rtx|gtx")
    });
    if !fault {
        return json!({"fault":false});
    }
    let names = driver_names(&rows);
    let seen = acknowledged
        .as_array()
        .is_some_and(|list| list.iter().any(|v| v == &names));
    json!({"fault":true,"names":names,"acknowledged":seen})
}

pub fn driver_neural_fault(acknowledged: &Value) -> Value {
    let consumer = crate::runtime::catalog()["packs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|pack| pack["id"] == "renodx-nr")
        .and_then(|pack| pack["files"].as_array())
        .into_iter()
        .flatten()
        .find(|row| row["path"] == "renodx-dlss5.addon64")
        .and_then(|row| row["sha256"].as_str())
        .unwrap_or_default();
    // A known-good model consumer never needs a driver question.
    if !faulting_consumer(consumer) {
        return json!({"fault":false});
    }
    driver_warning(
        &video::smi(false).unwrap_or_default(),
        consumer,
        acknowledged,
    )
}

/// The renderer receives inventory labels only. Device identities stay local
/// to the inventory merge and are never placed in the IPC result.
pub fn environment() -> Value {
    let (build, ubr, mode) = system::registry();
    let preference = match mode {
        Some(1) => "disabled",
        Some(2) => "enabled",
        _ => "unknown",
    };
    let source = if preference == "unknown" {
        "unavailable"
    } else {
        "registry:HwSchMode"
    };
    let inventory = adapters::enumerate();
    let ok = inventory.is_some();
    let inventory = inventory.unwrap_or_else(adapters::display_devices);
    let fallback = if ok && inventory.iter().any(adapters::Adapter::nvidia) {
        None
    } else {
        video::smi(false)
    };
    let (rows, hybrid) = adapters::normalize(Some(inventory), fallback.as_deref());
    let hybrid = if ok { hybrid } else { None };
    let wddm = system::desktop_driver_model().and_then(system::wddm);
    let vc_runtime = system::runtime();
    json!({
        "checkedAt": now(), "build":build, "ubr":ubr, "wddm":wddm,
        "hags":{"preference":preference, "effective":"unknown", "source":source},
        "adapters":rows, "adapterStatus":if ok {"ok"} else {"unknown"},
        "hybridGraphics":hybrid, "vcRuntime":vc_runtime,
    })
}

pub fn probe() -> Value {
    let mut data = system::hardware();
    let mut partial = false;
    let mut gpu = video::gpu(video::smi(true).as_deref(), || {
        adapters::enumerate().or_else(|| {
            partial = true;
            Some(adapters::display_devices())
        })
    });
    if partial && gpu["nvidiaPresent"] == false {
        gpu["nvidiaPresent"] = Value::Null;
    }
    data["gpu"] = gpu;
    data["checkedAt"] = now().into();
    data
}

pub fn describe(mut hardware: Value, display: Value) -> Value {
    let (profile, source) = video::profile(&hardware["gpu"]);
    hardware["display"] = display;
    hardware["activeProfile"] = profile.into();
    hardware["activeProfileInfo"] = PROFILES[profile].clone();
    json!({
        "ok": true, "hardwareProfile":profile, "hardwareProfileSource":source,
        "hardwareProfiles":&*PROFILES, "hardware":hardware,
    })
}
