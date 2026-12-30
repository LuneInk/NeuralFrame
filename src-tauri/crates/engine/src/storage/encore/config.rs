use super::{Value, config_error, document::Document, text};
use anyhow::{Result, ensure};
use serde_json::json;

const SPATIAL: [&str; 4] = [
    "spatialSharpness",
    "spatialAa",
    "spatialAaPlacement",
    "spatialAaQuality",
];
pub(super) const PASS: [&str; 4] = [
    "nrPass1Placement",
    "nrPass2Placement",
    "nrPass3Placement",
    "nrPass4Placement",
];
pub fn defaults() -> Value {
    json!({"mfgMode":"off","neuralMode":"off","neuralModelId":"310.8.SF-v2",
        "upscaling":"off","motion":"game","nrResolution":"custom","nrScale":75,"nrPasses":1,
        "nrPass1Placement":"inherit","nrPass2Placement":"inherit","nrPass3Placement":"inherit","nrPass4Placement":"inherit",
        "dlssRenderScale":"game","dlssCustomScale":67,
        "spatialSharpness":30,"spatialAa":"off","spatialAaPlacement":"before","spatialAaQuality":"high"})
}
fn or(v: &Value, fallback: Value) -> Value {
    if v.is_null() || v == "" {
        fallback
    } else {
        v.clone()
    }
}
fn extract(data: &Value) -> Value {
    let nr = &data["neuralRendering"]["core"];
    let fg = &data["frameGeneration"];
    let sr = &data["dlssSuperResolution"];
    let engine = &data["renderingEngines"]["frameGenerationEngine"];
    let mut out = defaults();
    if fg["frameGenerationWithoutGameFg"] == true {
        out["mfgMode"] = if data["renderingEngines"]
            .get("frameGenerationEngine")
            .is_none()
            || accepts(engine, &["game", "dlss-fg"])
        {
            match text(&fg["mode"]) {
                "" | "game" => json!("x2"),
                "fixed" => json!(format!(
                    "x{}",
                    or(&fg["multiplier"], json!(4))
                        .to_string()
                        .trim_matches('"')
                )),
                _ => json!("unsupported"),
            }
        } else {
            json!("unsupported")
        };
    }
    if nr["nrEnabled"] == true {
        out["neuralMode"] = json!("latest_compatible")
    }
    if sr["dlssWithoutGameDlss"] == true {
        out["upscaling"] = or(&sr["dlssWithoutGameDlssEngine"], json!("dlss"))
    }
    out["motion"] = or(&sr["presentOpticalFlow"], json!("game"));
    out["nrResolution"] = or(&nr["nrResolution"], json!("render"));
    out["nrScale"] = or(&nr["nrResolutionScale"], json!(67));
    out["nrPasses"] = if nr["nrPasses"] == 0 {
        json!(1)
    } else {
        or(&nr["nrPasses"], json!(1))
    };
    for (section, keys) in [
        (nr, &PASS[..]),
        (sr, &["dlssRenderScale", "dlssCustomScale"][..]),
        (&data["superResolutionSharpening"], &SPATIAL[..]),
    ] {
        for key in keys {
            if !section[key].is_null() {
                out[key] = section[key].clone()
            }
        }
    }
    out
}
pub fn read(source: &str) -> Result<Value> {
    Ok(extract(&Document::parse(source)?.data))
}
fn accepts(value: &Value, options: &[&str]) -> bool {
    value.as_str().is_some_and(|s| options.contains(&s))
}
pub fn spatial(settings: &Value) -> bool {
    accepts(&settings["upscaling"], &["mwsr", "nis", "fsr1"])
}
fn between(value: &Value, low: u64, high: u64) -> bool {
    value.as_u64().is_some_and(|v| (low..=high).contains(&v))
}
fn changed(s: &Value, b: &Value, key: &str) -> bool {
    s.get(key).is_some() && s[key] != b[key]
}

fn validate(s: &Value, caps: &Value, b: &Value, switching: bool) -> Result<()> {
    let nr = s["neuralMode"] != "off";
    ensure!(
        accepts(&s["mfgMode"], &["off", "x2", "x3", "x4", "x5", "x6"])
            && accepts(&s["neuralMode"], &["off", "latest_compatible", "legacy"])
            && (spatial(s) || accepts(&s["upscaling"], &["off", "dlss"]))
            && accepts(
                &s["motion"],
                &["game", "encore", "shader", "quality", "fast"]
            )
            && (!nr
                || (accepts(
                    &s["nrResolution"],
                    &[
                        "render",
                        "output",
                        "quality",
                        "balanced",
                        "performance",
                        "ultra-performance",
                        "custom"
                    ]
                ) && between(&s["nrScale"], 33, 100)
                    && between(&s["nrPasses"], 1, 4))),
        config_error("Encore 参数包含尚未适配的值，请重新选择。")
    );
    let selecting = spatial(s) && (s["upscaling"] != b["upscaling"] || switching);
    for key in SPATIAL {
        if !selecting && !changed(s, b, key) {
            continue;
        }
        ensure!(
            caps["spatialUpscaling"] == true,
            config_error("空间超分参数需要已适配的 Encore 2.5.0。")
        );
        let value = s.get(key).unwrap_or(&b[key]);
        let ok = match key {
            "spatialSharpness" => between(value, 0, 100),
            "spatialAa" => accepts(value, &["off", "smaa", "fxaa"]),
            "spatialAaPlacement" => accepts(value, &["before", "after"]),
            _ => accepts(value, &["low", "medium", "high", "ultra"]),
        };
        ensure!(ok, config_error("Encore 空间超分的锐化或抗锯齿参数无效。"));
    }
    for key in PASS {
        if s.get(key).is_none() || (s[key] == b[key] && !(nr && b["neuralMode"] == "off")) {
            continue;
        }
        ensure!(
            accepts(&s[key], &["inherit", "before-sr", "after-sr", "present"]),
            config_error("Encore 神经渲染处理位置无效。")
        );
        if caps["nrPassPlacement"] != true {
            ensure!(
                s[key] == "inherit",
                config_error("逐遍神经渲染处理位置需要 Encore 2.4.0 或更新版本。")
            );
            ensure!(
                s[key] == b[key],
                config_error("当前 Encore 不支持修改逐遍神经渲染处理位置，请先选择支持的版本。")
            );
        }
    }
    if changed(s, b, "dlssRenderScale") {
        ensure!(
            accepts(
                &s["dlssRenderScale"],
                &[
                    "game",
                    "dlaa",
                    "ultra",
                    "quality",
                    "balanced",
                    "performance",
                    "ultra-performance",
                    "custom"
                ]
            ),
            config_error("Encore DLSS 渲染比例无效。")
        );
    }
    if s.get("dlssCustomScale").is_some()
        && (changed(s, b, "dlssCustomScale")
            || (s["dlssRenderScale"] == "custom" && b["dlssRenderScale"] != "custom"))
    {
        let min = caps["dlssCustomScaleMin"].as_u64().unwrap_or(50);
        ensure!(
            between(&s["dlssCustomScale"], min, 100),
            config_error(format!(
                "当前 Encore 的 DLSS 自定义渲染比例范围为 {min}–100%。"
            ))
        );
    }
    Ok(())
}

pub fn configure(
    source: &str,
    s: &Value,
    native: bool,
    caps: &Value,
    switching: bool,
) -> Result<String> {
    let doc = Document::parse(source)?;
    let original = &doc.data;
    let baseline = extract(original);
    validate(s, caps, &baseline, switching)?;
    for key in [
        "frameGeneration",
        "neuralRendering",
        "dlssSuperResolution",
        "renderingEngines",
        "smoothMotion",
    ] {
        ensure!(
            original.get(key).is_none_or(Value::is_object),
            config_error("Encore 配置字段类型不兼容，已保留原文件。")
        );
    }
    ensure!(
        original["neuralRendering"]
            .get("core")
            .is_none_or(Value::is_object),
        config_error("Encore 神经渲染字段类型不兼容，已保留原文件。")
    );
    ensure!(
        !native || s["upscaling"] == "off",
        config_error("游戏已有原生 DLSS 超分，请使用游戏内的超分设置。")
    );
    let nr = s["neuralMode"] != "off";
    let fg = s["mfgMode"] != "off";
    let mut patch = json!({
        "configVersion":4,
        "frameGeneration":{"frameGenerationWithoutGameFg":fg},
        "neuralRendering":{"core":{"nrEnabled":nr,"nrWithoutGameDlss":nr && !native}},
        "dlssSuperResolution":{"dlssWithoutGameDlss":s["upscaling"]!="off","presentOpticalFlow":s["motion"]}
    });
    if fg {
        if s["mfgMode"] != baseline["mfgMode"] {
            patch["renderingEngines"]["frameGenerationEngine"] = json!("dlss-fg");
            patch["frameGeneration"]["mode"] = json!("fixed");
            patch["frameGeneration"]["multiplier"] =
                json!(text(&s["mfgMode"])[1..].parse::<u32>()?);
        }
        patch["smoothMotion"]["smoothMotionEnabled"] = json!(false);
    }
    let sr = &mut patch["dlssSuperResolution"];
    if s["upscaling"] != "off" {
        sr["dlssWithoutGameDlssEngine"] = s["upscaling"].clone()
    }
    if (spatial(s) && s["upscaling"] != baseline["upscaling"])
        || original["dlssSuperResolution"]
            .get("dlssWithoutGameDlssOutput")
            .is_none()
    {
        sr["dlssWithoutGameDlssOutput"] = json!(if spatial(s) { "screen" } else { "game" });
    }
    for key in SPATIAL {
        if changed(s, &baseline, key) {
            patch["superResolutionSharpening"][key] = s[key].clone()
        }
    }
    let core = &mut patch["neuralRendering"]["core"];
    if nr {
        core["nrPasses"] = s["nrPasses"].clone();
        core["nrResolution"] = s["nrResolution"].clone();
        core["nrResolutionScale"] = s["nrScale"].clone();
    }
    for key in PASS {
        if changed(s, &baseline, key) {
            core[key] = s[key].clone()
        }
    }
    for key in ["dlssRenderScale", "dlssCustomScale"] {
        if changed(s, &baseline, key) {
            ensure!(
                native || (key == "dlssRenderScale" && s[key] == "game"),
                config_error("DLSS 渲染比例覆盖需要游戏已有原生 DLSS 超分。")
            );
            patch["dlssSuperResolution"][key] = s[key].clone()
        }
    }
    if original["neuralRendering"]["core"]
        .get("nrPlacement")
        .is_none()
    {
        patch["neuralRendering"]["core"]["nrPlacement"] = json!("after-sr")
    }
    if original["frameGeneration"]
        .get("flipMeteringBypass")
        .is_none()
    {
        patch["frameGeneration"]["flipMeteringBypass"] = json!("auto")
    }
    doc.update(&patch)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_manual_tuning_and_checks_binary_capabilities() {
        let mut settings = defaults();
        settings["mfgMode"] = json!("x4");
        settings["upscaling"] = json!("fsr1");
        let config = r#"{"frameGeneration":{"flipMeteringBypass":"manual"},"private":true}"#;
        assert!(configure(config, &settings, false, &Value::Null, false).is_err());
        let modern = json!({"spatialUpscaling":true});
        let configured = configure(config, &settings, false, &modern, false).unwrap();
        let value = Document::parse(&configured).unwrap().data;
        assert_eq!(value["frameGeneration"]["flipMeteringBypass"], "manual");
        assert_eq!(value["private"], true);
        assert_eq!(
            value["dlssSuperResolution"]["dlssWithoutGameDlssOutput"],
            "screen"
        );
        let read = read(&configured).unwrap();
        assert_eq!(read["mfgMode"], "x4");
        assert_eq!(read["upscaling"], "fsr1");
    }
}
