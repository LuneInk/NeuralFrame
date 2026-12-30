//! Resolve installed, preferred and available component versions.

//! Resolve a reviewed archive only by its upstream asset ID or its exact
//! prepared package ID. Identical version labels never establish file identity.
mod files;
mod options;

use super::{compare_versions, rows, text, version_parts};
pub use files::{
    can_target_file_row, installed_component_info, option_matches_installed, option_targets_row,
};
pub use options::{
    collect_engine_options, collect_replaceable_options, downloadable, engine_matches_constraints,
};
use serde_json::{Value, json};

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.0),
        _ => true,
    }
}

fn or<'a>(value: &'a Value, default: &'a Value) -> &'a Value {
    if truthy(value) { value } else { default }
}

fn any(record: &Value, names: &[&str]) -> bool {
    names.iter().any(|name| truthy(&record[*name]))
}
fn candidates(library: &Value) -> &[Value] {
    rows(&library["updates"]["candidates"])
}

fn accepted(entry: &Value) -> bool {
    let state = &entry["compatibility"];
    entry.is_object()
        && !any(entry, &["withdrawn", "stale", "releaseOnly"])
        && !any(state, &["verificationIssue", "legacyOnly"])
        && !matches!(
            text(&state["assessment"]),
            "unsupported" | "verify" | "route-version"
        )
}

fn stable(option: &Value) -> bool {
    let parts = version_parts(text(&option["version"]), false);
    truthy(&parts["version"])
        && parts["stage"].as_i64().is_some_and(|s| s >= 0)
        && !any(option, &["prerelease", "stale", "withdrawn"])
}

fn pinned<'a>(
    policy: &Value,
    options: &'a [Value],
    library: &Value,
    component: &str,
) -> Option<&'a Value> {
    if truthy(&policy["packageId"]) {
        return options
            .iter()
            .find(|o| o["packageId"] == policy["packageId"]);
    }
    if truthy(&policy["candidateId"]) {
        let release = candidates(library)
            .iter()
            .find(|r| r["component"] == component && r["id"] == policy["candidateId"])?;
        if !accepted(release) || truthy(&release["prerelease"]) {
            return None;
        }
        if truthy(&release["cachedPackageId"]) {
            return options
                .iter()
                .find(|o| o["packageId"] == release["cachedPackageId"]);
        }
        return options.iter().find(|o| {
            o["candidateId"] == release["id"]
                || truthy(&release["pairedPackId"]) && o["packId"] == release["pairedPackId"]
        });
    }
    if truthy(&policy["packId"]) {
        let pack = rows(&library["runtimePacks"])
            .iter()
            .find(|p| p["component"] == component && p["id"] == policy["packId"])?;
        if !accepted(pack) {
            return None;
        }
        return options
            .iter()
            .find(|o| {
                truthy(&o["packageId"]) && rows(&pack["packageIds"]).contains(&o["packageId"])
            })
            .or_else(|| options.iter().find(|o| o["packId"] == pack["id"]));
    }
    None
}

fn engine_installed(current: &Value) -> Value {
    let version = or(&current["version"], &Value::Null);
    json!({"present":truthy(version),"version":version,"packageId":or(&current["packageId"],&Value::Null),
        "recommended":truthy(&current["recommended"]),"label":version})
}

pub fn engine_matches_current(option: &Value, current: &Value) -> bool {
    if option.is_null() || !truthy(&current["version"]) {
        return false;
    }
    if truthy(&option["engine"]["sha256"]) && truthy(&current["sha256"]) {
        return option["engine"]["sha256"] == current["sha256"];
    }
    if truthy(&option["packageId"]) && truthy(&current["packageId"]) {
        return option["packageId"] == current["packageId"];
    }
    compare_versions(text(&option["version"]), text(&current["version"])).is_eq()
}

fn resolve(input: &Value, engine: bool) -> Value {
    let component = text(&input["component"]);
    let default = json!({"mode":"recommended"});
    let policy = if truthy(&input["policy"]["mode"]) {
        &input["policy"]
    } else {
        &default
    };
    let mode = text(&policy["mode"]);
    let options = if engine {
        collect_engine_options(input)
    } else {
        collect_replaceable_options(input)
    };
    let stable = options.iter().filter(|o| {
        if !stable(o) {
            return false;
        }
        if component != "dlss-nr" {
            return true;
        }
        let origin = o
            .get("pkg")
            .or_else(|| o.get("pack"))
            .unwrap_or(&o["candidate"]);
        truthy(&input["gpuSm"])
            && rows(&origin["modelRequirements"]["architectures"]).contains(&input["gpuSm"])
    });
    let latest = stable.clone().next().unwrap_or(&Value::Null);
    let recommended = stable
        .into_iter()
        .find(|o| o["recommended"] == true)
        .unwrap_or(&Value::Null);
    let planned = match mode {
        "recommended" if !engine => &Value::Null,
        "recommended" => recommended,
        "latest" => latest,
        _ => pinned(policy, &options, &input["library"], component).unwrap_or(&Value::Null),
    };
    let unavailable =
        (engine || mode != "recommended") && (planned.is_null() || truthy(&planned["withdrawn"]));
    let installed = if engine {
        engine_installed(&input["current"])
    } else {
        installed_component_info(input, &options, truthy(&planned["nativeOnly"]))
    };
    let already = if engine {
        engine_matches_current(planned, &input["current"])
    } else {
        option_matches_installed(planned, &installed)
    };
    let download = if !planned.is_null() && planned["cached"] != true {
        json!({"dependency":planned["dependency"],"name":planned["downloadName"],"size":planned["size"]})
    } else {
        Value::Null
    };
    let current = text(&installed["version"]);
    let change = !planned.is_null()
        && !already
        && (if engine {
            installed["present"] == true
        } else {
            mode != "recommended"
        });
    let update = change
        && !current.is_empty()
        && compare_versions(text(&planned["version"]), current).is_gt();
    let available = if !latest.is_null()
        && (if engine {
            installed["present"] == true
        } else {
            !option_matches_installed(latest, &installed)
        })
        && (current.is_empty() || compare_versions(text(&latest["version"]), current).is_gt())
    {
        latest
    } else {
        &Value::Null
    };
    json!({
        "component":component,"mode":mode,"policy":policy,"options":options,"installed":installed,
        "recommended":recommended,"latestCompatible":latest,"planned":planned,"unavailable":unavailable,
        "needsDownload":download,"alreadyInstalled":already,"hasChange":change,"hasUpdate":update,"availableUpdate":available
    })
}

pub fn resolve_engine(input: &Value) -> Value {
    resolve(input, true)
}
pub fn resolve_replaceable(input: &Value) -> Value {
    resolve(input, false)
}
