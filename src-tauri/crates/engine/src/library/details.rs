//! Per-executable setup targets and the public game details response.
mod monitor;
pub mod presets;
pub use monitor::{addon_proxy, addon_proxy_staged, inspect_performance_monitor, monitor_host};

use super::{effective, inspection::hosts, key, routes};
use crate::{hardware::enhanced::mfg, storage::wuwa};
use serde_json::{Value, json};
use std::path::Path;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn matches_exe(root: &Path, install: &Value, path: &Path) -> bool {
    install["exe"]
        .as_str()
        .is_some_and(|exe| !exe.is_empty() && key(&root.join(exe)) == key(path))
}

/// API overrides affect the candidate, never its native feature evidence.
pub fn setup_target(root: &Path, scan: &Value, exe: &Value, api_override: &str) -> Value {
    let Some(path) = exe["path"].as_str().map(Path::new) else {
        return Value::Null;
    };
    let mut target = effective(exe, api_override);
    let local = if scan["chosen"]["path"]
        .as_str()
        .is_some_and(|chosen| key(Path::new(chosen)) == key(path))
    {
        scan
    } else {
        &Value::Null
    };
    for (field, check) in [
        (
            "hasNativeDlss",
            routes::native_dlss_present as fn(&Value) -> bool,
        ),
        ("hasNativeUpscaler", routes::native_upscaler_present),
        (
            "hasXeMfgDx12Upscaler",
            routes::native_xemfg_dx12_upscaler_present,
        ),
        ("hasNativeDlssFg", routes::native_dlss_fg_present),
        ("hasNativeFg", routes::native_fg_present),
    ] {
        if target[field].is_null() {
            target[field] = json!(check(local));
        }
    }
    let protected = wuwa::game_root(root, path).is_some();
    target["launcherProtected"] = json!(protected);
    target["hasAnrAddonHost"] = json!(
        target["bitness"] == 64
            && target["hasNativeDlssFg"] == true
            && (target["api"] == "vulkan" || target["apiLabel"] == "DirectX 12")
            && hosts::supports_host(path, text(&target["api"]), "FGNvngxReplacement")
    );
    if routes::supports_mfg(&target) && !protected {
        let install = if matches_exe(root, &scan["install"], path) {
            &scan["install"]
        } else {
            &Value::Null
        };
        match mfg::classic_target(&target, install, "auto", true) {
            Ok(check) => {
                target["classicMfgBackend"] = check["backend"].clone();
                target["classicMfgIssue"] = check["issue"].clone();
            }
            Err(error) => target["classicMfgIssue"] = json!(error.to_string()),
        }
    }
    target
}

use super::{
    api_preference, cards,
    compatibility::{GuardChecks, target_issue},
    foreign, inspection, reshade_proxy,
};

fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn copy_fields(out: &mut Value, source: &Value, fields: &[&str]) {
    for name in fields {
        if let Some(value) = source.get(*name) {
            out[*name] = value.clone()
        }
    }
}

/// Shared by the details and enhanced-status panels during the same live read.
/// Keep the raw renderer in the response and apply the user's choice only to
/// preflight. A preference saved during a read invalidates the affected target.
pub struct Inspection {
    pub scan: Value,
    prepared: Vec<(String, Value)>,
}

impl Inspection {
    pub fn prepare(root: &Path, mut scan: Value, state: &Value) -> Self {
        let mut prepared = Vec::new();
        for i in 0..rows(&scan["exeCandidates"]).len() {
            let exe = &scan["exeCandidates"][i];
            let path = Path::new(text(&exe["path"]));
            let selected = api_preference(state, root, path);
            let target = setup_target(root, &scan, exe, selected);
            let monitor = inspect_performance_monitor(root, &target, &scan["install"]);
            if exe["path"] == scan["chosen"]["path"] && scan["chosen"].is_object() {
                scan["chosen"]["performanceMonitor"] = monitor.clone();
            }
            scan["exeCandidates"][i]["performanceMonitor"] = monitor;
            prepared.push((selected.to_owned(), target));
        }
        Self { scan, prepared }
    }

    fn candidates(&self, root: &Path, state: &Value, checks: &mut GuardChecks) -> Vec<Value> {
        rows(&self.scan["exeCandidates"]).iter().zip(&self.prepared).map(|(exe,(selected,prepared))|{
            let path=Path::new(text(&exe["path"]));
            let api=api_preference(state,root,path);
            let mut target=if api==selected{prepared.clone()}else{setup_target(root,&self.scan,exe,api)};
            let guards=checks.inspect(root,Some(path));
            copy_fields(&mut target,&guards,&["antiCheatWarning","antiCheatComponents"]);
            let recommendation=routes::recommendation(&self.scan,&target);
            let mut row=json!({
                "installIssue":target_issue(root,Some(path)),
                "apiOverride":api,"reshadeProxy":reshade_proxy(state,root,path),
                "apiChoices":exe["apiChoices"].as_array().map(|_|exe["apiChoices"].clone()).unwrap_or_else(||json!([{"api":exe["api"],"label":exe["apiLabel"]}])),
                "routes":routes::setup_routes(&target),
                "recommendedRoute":recommendation["route"],"recommendationReason":recommendation["reason"]
            });
            copy_fields(&mut row,exe,&["rel","path","apiLabel","api","bitness","size","via","emulator","performanceMonitor"]);
            copy_fields(&mut row,&target,&[
                "antiCheatWarning","antiCheatComponents","hasNativeDlss","hasNativeUpscaler",
                "hasXeMfgDx12Upscaler","hasXeMfgVkUpscaler","hasXeMfgDlssSrDx12","hasXeMfgDlssSrVk",
                "hasXeMfgDlssRrDx12","hasXeMfgDlssRrVk","hasXeMfgDlssFgDx12","hasGameStreamlineFg",
                "steamMiles","sm86NativeKinds","xeMfgHostCurrent","xeMfgOptiHost","hasOptiScalerConfig",
                "optiFgHost","hasOptiFgDx12Upscaler","optiFgInputs","hasNativeDlssFg","hasNativeFg",
                "hasAnrAddonHost","classicMfgBackend","classicMfgIssue","launcherProtected"
            ]);
            row
        }).collect()
    }

    pub fn details(
        &self,
        root: &Path,
        state: &Value,
        payload: &Path,
        preferred_opti: &Value,
    ) -> Value {
        let scan = &self.scan;
        let chosen = &scan["chosen"];
        let install = &scan["install"];
        let hosts = ["nvngx_dlss.dll", "nvngx_dlssnr.dll"]
            .into_iter()
            .filter_map(|name| cards::feeder_host_runtime(root, chosen, name))
            .collect::<Vec<_>>();
        let primary = scan
            .get("primaryDlss")
            .filter(|v| v.is_object())
            .or_else(|| hosts.iter().find(|file| file["name"] == "nvngx_dlss.dll"));
        let current = primary.map(|file| {
            let mut item = json!({});
            copy_fields(&mut item, file, &["rel", "version", "bitness"]);
            item
        });
        let files = rows(&scan["dlssFiles"])
            .iter()
            .chain(&hosts)
            .chain(rows(&scan["streamlineFiles"]))
            .chain(rows(&scan["upscalerFiles"]))
            .map(|file| {
                let mut item = json!({});
                copy_fields(
                    &mut item,
                    file,
                    &["rel", "name", "version", "featureMismatch"],
                );
                item
            })
            .collect::<Vec<_>>();
        let mut checks = GuardChecks::default();
        let exes = self.candidates(root, state, &mut checks);
        let selected = exes
            .iter()
            .find(|exe| exe["path"] == chosen["path"])
            .unwrap_or(&Value::Null);
        let guards = checks.inspect(root, chosen["path"].as_str().map(Path::new));
        let backup = scan["hasBackup"] == true;
        let mut result = json!({
            "ok":chosen.is_object(), "reason":if chosen.is_object(){&Value::Null}else{&scan["emptyReason"]},
            "exe":chosen["rel"],"exePath":chosen["path"],"api":chosen["apiLabel"],"apiKey":chosen["api"],
            "bitness":chosen["bitness"],"via":chosen["via"],"installedRoute":install["route"],
            "launcherProtected":selected["launcherProtected"]==true,
            "installedApi":install["api"],"installedExe":install["exe"],"previousReShadeRoute":install["previousReShadeRoute"],
            "preferredOptiVersion":preferred_opti,"recommendedRoute":selected["recommendedRoute"],
            "linux":false,"protonRequired":false,"exes":exes,"files":files,"currentDlss":current,
            "addon":scan["addonPresent"],"reshade":scan["reshade"],
            "hasBackup":backup || root.join("_DLSS5_Backup/pending-switch.json").exists(),
            "foreignInstalls":foreign::inspect(root,scan,backup || install.is_object()),
            "newDlss":inspection::bundled_dlss_version(payload)
        });
        copy_fields(
            &mut result,
            &guards,
            &["antiCheatWarning", "antiCheatComponents"],
        );
        copy_fields(&mut result, scan, &["emulator"]);
        if let Some(label) = install.get("apiLabel") {
            result["installedApiLabel"] = label.clone();
        }
        if let Some(proxy) = install.get("reshadeProxy") {
            result["installedReShadeProxy"] = proxy.clone();
        }
        if let Some(opti) = install.get("optiscaler") {
            result["optiscaler"] = opti.clone();
            if let Some(presets) = presets::inspect(root, install) {
                result["optiscaler"]["presets"] = presets
            }
        }
        result
    }
}
