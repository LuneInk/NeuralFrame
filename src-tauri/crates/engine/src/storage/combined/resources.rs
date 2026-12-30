//! Preferences are scoped to the exact executable. A module-only edit inherits
//! that module's runtime before falling back to a shared stack.
use super::*;
use crate::hardware::{models, policy};
use std::collections::HashSet;

pub(super) fn resolve(scan: &Value, config: &Value, previous: &Value) -> Value {
    let mut out = config.clone();
    let target = &scan["chosen"];
    let gpu = &config["detectedHardware"]["gpu"];
    let saved = enhanced::saved_profile(previous);
    let budget = policy::resolve(
        &json!({"requestedPreset":config["resourcePreset"],"manifestPreset":enhanced::saved_preset(previous),"manifestProfile":saved,"gpu":gpu}),
    );
    let legacy = policy::preset(&config["resourcePreset"]).is_none()
        && (!text(&config["hardwareProfile"]).is_empty()
            || !text(&config["defaultHardwareProfile"]).is_empty());
    if legacy {
        let settings = json!({"requestedProfile":config["hardwareProfile"],"manifestProfile":saved,"defaultProfile":config["defaultHardwareProfile"]});
        out["hardwareProfile"] = json!(policy::select(&settings, gpu).0);
        out["resourcePreset"] = Value::Null;
        out["resourceTier"] = policy::legacy_tier(&out["hardwareProfile"])
            .map_or_else(|| budget["tier"].clone(), Value::from);
    } else {
        out["hardwareProfile"] = budget["profileId"].clone();
        out["resourcePreset"] = budget["preset"].clone();
        out["resourceTier"] = budget["tier"].clone();
    }
    out["autoResourceTier"] = budget["autoTier"].clone();
    if text(&config["runtimeStack"]).is_empty() {
        let (fallback, stacks) =
            if text(&config["route"]).is_empty() && previous["route"] != "optiscaler" {
                enhanced::saved_runtime_stacks(previous)
            } else {
                (Value::Null, Value::Null)
            };
        let module = if config.get("neuralMode").is_none() {
            &stacks["mfg"]
        } else if config.get("mfgMode").is_none() {
            &stacks["neural"]
        } else {
            &Value::Null
        };
        out["runtimeStack"] = if module.is_string() {
            module.clone()
        } else if fallback.is_string() {
            fallback
        } else {
            policy::evaluate("runtimeStack",&json!({"gpu":gpu,"fallbackProfile":text(&gpu["name"]).is_empty().then_some(&out["hardwareProfile"])})).unwrap_or_default()
        };
    }
    out["neuralModelId"] = json!(models::normalize(text(&config["neuralModelId"])));
    out["gpuName"] = gpu["name"].clone();
    out["nvidiaPresent"] = gpu["nvidiaPresent"].clone();
    out["target"] = target.clone();
    out["exePath"] = target["path"].clone();
    for key in ["api", "apiLabel", "bitness", "emulator"] {
        out[key] = target[key].clone();
    }
    out
}

pub(super) fn selected_model(
    tx: &Transaction,
    scan: &Value,
    config: &Value,
    id: &str,
    exclude_previous: bool,
) -> Result<Option<Value>> {
    let expected = text(&config["neuralModelSha256"]);
    let cached = models::list(
        config["payloadDir"].as_str().map(Path::new),
        config["userDataDir"].as_str().map(Path::new),
        text(&config["gpuName"]),
    )?;
    if let Some(found) = cached.into_iter().find(|m| {
        m["availableOnDisk"] == true
            && models::matches(m, id)
            && (expected.is_empty() || m["sha256"] == expected)
    }) {
        return Ok(Some(found));
    }
    let mut excluded = HashSet::new();
    if exclude_previous && let Some(old) = tx.active_manifest()? {
        for path in rows(&old["added"])
            .iter()
            .chain(rows(&old["replaced"]).iter().map(|r| &r["rel"]))
        {
            excluded.insert(key(&tx.safe(text(path))?));
        }
    }
    enhanced::find_game_model(tx, scan, id, expected, &excluded)
}

pub(super) fn prepare(
    tx: &Transaction,
    scan: &Value,
    config: &Value,
    mut request: Value,
    enable_model: bool,
    exclude_previous: bool,
) -> Result<Option<Value>> {
    let id = text(&config["neuralModelId"]);
    let mut selected = None;
    if enable_model && !id.is_empty() {
        selected = selected_model(tx, scan, config, id, exclude_previous)?;
        if selected.is_some() {
            request["customModel"] = json!(true);
        } else {
            let model=models::action("download",&json!({"id":id,"expectedSha256":config["neuralModelSha256"],"gpuName":config["gpuName"]}))
                .map_err(|e| rejected(e.code,e.message))?;
            if model.is_null() && id != "310.8.SF-v2" {
                return Err(rejected(
                    "errModelNotOnDisk",
                    "请先在模型库导入所选神经渲染模型。",
                ));
            }
            request["modelDownload"] = model;
        }
    }
    let lib = crate::components::Library::new(
        Path::new(text(&config["userDataDir"])),
        Path::new(text(&config["resources"])),
    );
    crate::runtime::Cache::new(&lib).require(&request)?;
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn module_edits_reuse_their_own_runtime_and_legacy_preference() {
        let previous = json!({"mfg":{"mode":"x2","runtimeStack":"baseline-310.9.1"},"neuralRendering":{"mode":"latest_compatible","runtimeStack":"oct2026-310.9.16"}});
        let mut config = json!({"mfgMode":"x4","hardwareProfile":"rtx40_desktop","detectedHardware":{"gpu":{"name":"RTX 5060","vramTotalMB":8192}}});
        let result = resolve(&Value::Null, &config, &previous);
        assert_eq!(result["runtimeStack"], "baseline-310.9.1");
        assert_eq!(result["resourceTier"], "full");
        assert_eq!(result["autoResourceTier"], "saving");
        assert!(result["resourcePreset"].is_null());
        config.as_object_mut().unwrap().remove("mfgMode");
        config["neuralMode"] = json!("legacy");
        config["resourcePreset"] = json!("auto");
        let result = resolve(&Value::Null, &config, &previous);
        assert_eq!(result["runtimeStack"], "oct2026-310.9.16");
        assert_eq!(result["resourceTier"], "saving");
    }
}
