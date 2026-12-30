//! Adapter from route options to MFG Unlocker's standalone settings. Fields
//! the player tuned manually survive changes to unrelated options.
use super::*;
use crate::hardware::enhanced::budget_changed;

pub(super) fn validate(config: &Value) -> Result<()> {
    if let Some(input) = config.get("mfgAdvanced") {
        for (name, value) in input
            .as_object()
            .ok_or_else(|| fail("独立加载高级设置格式无效。"))?
        {
            let valid = match name.as_str() {
                "model" => value
                    .as_f64()
                    .is_some_and(|n| (0.0..=2.0).contains(&n) && n.fract() == 0.),
                "structure" | "tone" => value.as_f64().is_some_and(|n| (0.0..=2.0).contains(&n)),
                "character" => value.as_f64().is_some_and(|n| (-1.0..=2.0).contains(&n)),
                "characterMask" | "diagnosticLogging" => value.is_boolean(),
                _ => false,
            };
            ensure!(valid, fail(format!("独立加载高级设置无效：{name}")));
        }
    }
    ensure!(
        config
            .get("resetNeuralTuning")
            .is_none_or(Value::is_boolean),
        fail("重置神经渲染设置必须是布尔值。")
    );
    ensure!(
        config
            .get("mfgPackageId")
            .is_none_or(|v| *v == "" || journal::valid_hash(v)),
        fail("独立加载器版本选择无效。")
    );
    ensure!(
        config
            .get("neuralMode")
            .is_none_or(|v| matches!(text(v), "off" | "legacy" | "latest_compatible"))
            && config.get("mfgMode").is_none_or(|v| matches!(
                text(v),
                "off" | "x2" | "x3" | "x4" | "x5" | "x6" | "dynamic" | "follow"
            )),
        fail("不支持此渲染模式或补帧倍率。")
    );
    Ok(())
}

fn neural(settings: &mut Value, config: &Value, previous: &Value) {
    let tier = config["resourceTier"]
        .as_str()
        .filter(|t| !t.is_empty())
        .unwrap_or(text(&config["hardwareProfile"]));
    let modern = matches!(tier, "saving" | "full");
    let apply_profile = previous.is_null() || (!modern && previous["hardwareProfile"] != tier);
    let apply_budget = modern && budget_changed(previous, config, tier);
    for (key, value) in neural_settings(tier).as_object().unwrap() {
        let scale = matches!(
            key.as_str(),
            "dlss5ResolutionScale" | "dlss5ResolutionScaleAuto"
        );
        let selector = scale
            || matches!(
                key.as_str(),
                "dlss5HookStage" | "dlss5PassCount" | "dlss5UpsampleFilter" | "dlss5UiCorrection"
            );
        if config["resetNeuralTuning"] == true
            || settings.get(key).is_none()
            || (apply_profile && selector)
            || (apply_budget && scale)
        {
            settings[key] = value.clone();
        }
    }
}

pub(super) fn save(
    config: &Value,
    manifest: &mut Value,
    settings: &mut Value,
    chosen: &Value,
    both_off: bool,
) {
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let nr = &config["neuralMode"];
    let fg = &config["mfgMode"];
    let hardware = &config["hardwareProfile"];
    if !nr.is_null() || both_off {
        let previous = &manifest["neuralRendering"];
        let mut record = json!({"mode":nr.as_str().unwrap_or("off"),"hardwareProfile":hardware,"profileAdapterVersion":2,"updatedAt":now});
        if enabled(nr) {
            neural(settings, config, previous);
            record["modelId"] = chosen["modelId"]
                .as_str()
                .filter(|m| !m.is_empty())
                .map_or_else(|| chosen["id"].clone(), |m| json!(m));
            record["sha256"] = chosen["sha256"].clone();
        } else {
            let id = [
                &config["neuralModelId"],
                &previous["rememberedModelId"],
                &previous["modelId"],
            ]
            .into_iter()
            .map(text)
            .find(|s| !s.is_empty())
            .map(models::normalize);
            record["rememberedModelId"] = json!(id);
        }
        for key in ["resourcePreset", "resourceTier"] {
            if !text(&config[key]).is_empty() {
                record[key] = config[key].clone();
            }
        }
        settings["dlss5"] = json!(enabled(nr));
        manifest["neuralRendering"] = record;
    }
    if !fg.is_null() || both_off {
        let mode = fg.as_str().unwrap_or("off");
        settings["followGame"] = json!(mode == "follow");
        settings["mode"] = json!(match mode {
            "follow" | "dynamic" => mode,
            _ => "fixed",
        });
        settings["multiplier"] = json!(
            mode.strip_prefix('x')
                .and_then(|s| s.parse::<u8>().ok())
                .unwrap_or(1)
        );
        if mode == "dynamic" {
            for (key, default) in [
                ("dynamicTargetFrameRate", json!(0)),
                ("dynamicExperimental56", json!(false)),
            ] {
                if settings.get(key).is_none() {
                    settings[key] = default;
                }
            }
        }
        manifest["mfg"] = json!({"mode":mode,"backend":"wuwa-proxy","multiplier":settings["multiplier"],"hardwareProfile":hardware,"updatedAt":now});
    }
    for (field, key) in [
        ("model", "dlss5Model"),
        ("structure", "dlss5StructureIntensity"),
        ("tone", "dlss5ToneIntensity"),
        ("characterMask", "dlss5CharacterMask"),
        ("character", "dlss5CharacterIntensity"),
    ] {
        if let Some(value) = config["mfgAdvanced"].get(field) {
            settings[key] = value.clone();
        }
    }
}
