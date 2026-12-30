//! Shared resource policy for deployment, previews and the model browser.
use super::{
    PROFILES,
    adapters::has,
    video::{architecture, detected_name, profile},
};
use serde_json::{Value, json};
use std::sync::LazyLock;

pub fn legacy_tier(id: &Value) -> Option<&'static str> {
    match id.as_str()? {
        "rtx40_desktop" | "rtx50_desktop" => Some("full"),
        "rtx40_laptop" => Some("saving"),
        _ => None,
    }
}

pub fn preset(id: &Value) -> Option<&str> {
    id.as_str()
        .filter(|v| matches!(*v, "auto" | "saving" | "full"))
}

fn auto(gpu: &Value) -> (&'static str, &'static str) {
    if gpu["detected"] != false
        && let Some(mb) = gpu["vramTotalMB"].as_f64().filter(|mb| *mb > 0.0)
    {
        return (if mb > 10240.0 { "full" } else { "saving" }, "vram");
    }
    let name = detected_name(gpu);
    let arch = architecture(name);
    // The 4050/4060 fallback excludes Ti suffixes (including "4060Ti").
    static LOW_END: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?-u:\b)40(?:50|60)").unwrap());
    let low_end = LOW_END.find_iter(name).any(|m| {
        !name[m.end()..]
            .trim_start()
            .get(..2)
            .is_some_and(|s| s.eq_ignore_ascii_case("ti"))
    });
    if arch["isLaptop"] != true
        && (arch["code"] == "blackwell"
            || (arch["code"] == "ada" && !low_end)
            || has!(name, r"\b(?:3080\s*Ti|3090|2080\s*Ti|TITAN)\b"))
    {
        ("full", "gpu-fallback")
    } else {
        ("saving", "fallback")
    }
}

pub fn resolve(data: &Value) -> Value {
    let (auto_tier, auto_source) = auto(&data["gpu"]);
    let (selected, source) = if let Some(value) = preset(&data["requestedPreset"]) {
        (value, "selected")
    } else if let Some(value) = preset(&data["manifestPreset"]) {
        (value, "manifest")
    } else if let Some(value) = legacy_tier(&data["manifestProfile"]).filter(|v| *v != auto_tier) {
        (value, "manifest")
    } else {
        ("auto", auto_source)
    };
    let tier = if selected == "auto" {
        auto_tier
    } else {
        selected
    };
    let full = tier == "full";
    let profile_id = if !full {
        "rtx40_laptop"
    } else if architecture(detected_name(&data["gpu"]))["code"] == "blackwell" {
        "rtx50_desktop"
    } else {
        "rtx40_desktop"
    };
    json!({"preset":selected,"tier":tier,"autoTier":auto_tier,"source":source,"profileId":profile_id,
           "scale":if full {1.0} else {0.75},"maxWorksets":if full {8} else {4}})
}

pub fn select<'a>(data: &'a Value, gpu: &Value) -> (&'a str, &'static str) {
    for (key, source) in [
        ("requestedProfile", "selected"),
        ("manifestProfile", "manifest"),
        ("defaultProfile", "default"),
    ] {
        if let Some(id) = data[key].as_str().filter(|id| PROFILES.get(*id).is_some()) {
            return (id, source);
        }
    }
    profile(gpu)
}

fn budget(data: &Value) -> Value {
    let profile = data
        .get("hardwareProfile")
        .cloned()
        .unwrap_or_else(|| "rtx40_laptop".into());
    let full = match data["resourceTier"].as_str() {
        Some(s) if !s.is_empty() => s == "full",
        _ => legacy_tier(&profile) == Some("full"),
    };
    let base = if full { 6800 } else { 5400 };
    let nr = if data.get("neuralMode").is_none_or(|v| v == "off") {
        0
    } else if full {
        920
    } else {
        680
    };
    let mfg = match data.get("mfgMode").map(|v| v.as_str().unwrap_or_default()) {
        None | Some("off") => 0,
        Some("x2") => {
            if full {
                420
            } else {
                340
            }
        }
        Some("x3") => {
            if full {
                620
            } else {
                510
            }
        }
        Some("x4") => {
            if full {
                820
            } else {
                660
            }
        }
        _ => {
            let mb = &data["vramTotalMB"];
            let mb = if mb == false || mb == "" || mb.as_f64() == Some(0.0) {
                &Value::Null
            } else {
                mb
            };
            return json!({"hardwareProfile":profile,"level":"unknown","vramTotalMB":mb,
                "summary":"动态、跟随游戏或高倍率模式没有固定显存估算，请以游戏中的实际占用为准。"});
        }
    };
    let total = base + nr + mfg;
    let measured = data["vramTotalMB"].as_f64().filter(|mb| *mb > 0.0);
    let left = measured.map(|mb| mb - total as f64);
    let usage = measured.map(|mb| (100.0 * total as f64 / mb).round());
    let warning = if full {
        Some(800)
    } else if nr + mfg > 800 {
        Some(1000)
    } else {
        None
    };
    let level = match left {
        None => "unknown",
        Some(mb) if mb < 400.0 => "critical",
        Some(mb) if warning.is_some_and(|n| mb < n as f64) => "caution",
        _ => "safe",
    };
    let summary = match (measured, left) {
        (Some(mb), Some(left)) => {
            format!("1080p 参考占用 {total} / {mb} MiB，参考余量 {left} MiB。")
        }
        _ => format!("1080p 参考占用 {total} MiB，未检测到显存容量。"),
    };
    json!({"hardwareProfile":profile,"resolution":"1920x1080","baseGame1080pMB":base,
        "neuralOverheadMB":nr,"mfgOverheadMB":mfg,"totalAddedOverheadMB":nr+mfg,
        "estimatedTotalMB":total,"vramTotalMB":measured,"headroomMB":left,"usagePercent":usage,
        "level":level,"criticalHeadroomMB":400,"warningHeadroomMB":warning,"summary":summary})
}

pub fn evaluate(operation: &str, data: &Value) -> Option<Value> {
    let gpu = &data["gpu"];
    Some(match operation {
        "architecture" => architecture(data["name"].as_str().unwrap_or_default()),
        "autoTier" => {
            let (tier, source) = auto(gpu);
            json!({"tier":tier,"source":source})
        }
        "runtimeStack" => {
            if architecture(detected_name(gpu))["code"] == "blackwell"
                || data["fallbackProfile"] == "rtx50_desktop"
            {
                "oct2026-310.9.16".into()
            } else {
                "baseline-310.9.1".into()
            }
        }
        "preset" => resolve(data),
        "profile" => {
            let (id, source) = select(data, gpu);
            json!({"id":id,"source":source})
        }
        "budget" => budget(data),
        _ => return None,
    })
}
