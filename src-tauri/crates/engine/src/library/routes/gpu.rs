//! Keep the read-only report and route preflight on one GPU policy. A
//! detected vendor name does not establish driver availability on its own.
use super::{Value, json};
use regex::Regex;
use std::sync::LazyLock;

macro_rules! matches_name {
    ($name:expr,$pattern:literal) => {{
        static PATTERN: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(concat!("(?i-u)", $pattern)).unwrap());
        PATTERN.is_match($name)
    }};
}

fn name(gpu: &Value) -> &str {
    gpu["name"].as_str().unwrap_or_default()
}

fn clean(raw: &str) -> String {
    static TRADEMARK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\((?:TM|R)\)|[™®]").unwrap());
    TRADEMARK
        .replace_all(raw, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn scene(gpu: &Value) -> Result<&'static str, &'static str> {
    let raw = clean(name(gpu));
    let name = raw.as_str();
    let present = &gpu["nvidiaPresent"];
    if name.is_empty() {
        return Err(
            "未识别到具体显卡型号，无法确认应使用 NVIDIA RTX 场景输入还是 AMD/Intel XeMFG 路径；请先在设置中检测显卡。",
        );
    }
    let supported = matches_name!(
        name,
        r"\bRTX\s*(?:20|30|40|50)\d{2}(?:\b|(?:Ti|Super|D|S)\b)|\b(?:Quadro\s+RTX|TITAN\s+RTX|RTX\s*(?:PRO\b(?u:.*)Blackwell|A\d{4}|\d{4}\s+Ada))\b"
    );
    let nvidia = supported || matches_name!(name, r"\b(?:NVIDIA|GeForce|Quadro|TITAN|GTX)\b");
    let amd = matches_name!(name, r"\b(?:AMD|Radeon)\b");
    let arc = matches_name!(name, r"\bArc\b");
    let intel = arc || matches_name!(name, r"\bIntel\b");
    if nvidia && (amd || intel) {
        return Err("显卡名称同时包含多家厂商标识，无法确认场景输入路径，请检查硬件检测结果。");
    }
    if nvidia {
        if present == false {
            return Err(
                "显卡检测结果冲突：型号为 NVIDIA，但当前环境未识别到 NVIDIA 显卡/驱动，请重新检测硬件。",
            );
        }
        if !supported {
            return Err(
                "MFG 场景输入的 NVIDIA DLSS 路径仅支持 RTX 20 / 30 / 40 / 50 系列显卡；GTX 及旧型号不支持。",
            );
        }
        if present != true {
            return Err("未能确认 NVIDIA 显卡驱动状态，请先完成硬件检测后再应用 RTX 场景输入。");
        }
        return Ok("nvidia");
    }
    if amd || intel {
        if present == true {
            return Err(
                "显卡检测结果冲突：环境标记为 NVIDIA，但识别到的显卡为 AMD/Intel，请重新检测硬件。",
            );
        }
        if intel && !arc {
            return Err(
                "MFG 场景输入的 Intel XeMFG 路径需要 Intel Arc 显卡；旧款核显（HD/UHD/Iris）不受支持。",
            );
        }
        if amd
            && matches_name!(
                name,
                r"\bRadeon\s+(?:RX\s*(?:[45]\d\d(?:X|XT)?\b|Vega\b)|(?:Pro\s+)?Vega\s+\d+\b|R[579]\s+M?\d{3}\b|HD\s*\d{4}\b|VII\b)"
            )
        {
            return Err("这款旧型号 AMD Radeon 不在 MFG 场景输入 XeMFG 支持范围内。");
        }
        if present != false {
            return Err(
                "未能确认非 NVIDIA 显卡检测状态，请先完成硬件检测后再应用 XeMFG 场景输入。",
            );
        }
        return Ok("xemfg");
    }
    Err(
        "未能确认此显卡是否支持 MFG 场景输入（需 NVIDIA RTX 20–50、AMD Radeon 或 Intel Arc 显卡）。",
    )
}

pub fn scene_feed_gpu_plan(gpu: &Value) -> Value {
    match scene(gpu) {
        Ok(vendor) => json!({"vendor":vendor,"reason":null}),
        Err(reason) => json!({"vendor":null,"reason":reason}),
    }
}

pub fn anr_gpu_reason(raw: &str) -> Option<&'static str> {
    let name = clean(raw);
    if matches_name!(&name, r"\bGTX\s*(?:[2-9]\d\d|10\d\d)\b") {
        Some("ANR FG 需要支持的 FP16 显卡。")
    } else if matches_name!(&name, r"\bIntel\b")
        && matches_name!(
            &name,
            r"\b(?:(?:U?HD) Graphics|Iris(?: Xe| Plus| Pro)? Graphics|Iris Xe MAX)\b"
        )
    {
        Some("这款 Intel 显卡不在 ANR FG 的支持列表内。")
    } else if matches_name!(
        &name,
        r"\bRadeon\s+(?:RX\s*(?:[456]\d\d(?:X|XT)?\b|Vega\b)|(?:Pro\s+)?Vega\s+\d+\b|R[579]\s+M?\d{3}\b|HD\s*\d{4}\b|VII\b)"
    ) {
        Some("这款 Radeon 不在 ANR FG 的支持列表内。")
    } else {
        None
    }
}

pub fn gpu_reason(route: &str, gpu: &Value) -> Option<&'static str> {
    if gpu.is_null() {
        return None;
    }
    let no_nvidia = gpu["nvidiaPresent"] == false;
    match route {
        "mfg-scene-feed" => scene(gpu).err(),
        "anr" | "anr-addon" => anr_gpu_reason(name(gpu)),
        "encore"
            if no_nvidia
                || !matches_name!(
                    name(gpu),
                    r"\bRTX\s*(?:20|30|40|50)\d{2}(?:\b|(?:Ti|Super|D)\b)"
                ) =>
        {
            Some("Encore 首批适配需要识别到 NVIDIA RTX 20 / 30 / 40 / 50 显卡。")
        }
        s if s.starts_with("sm86")
            && (no_nvidia || !matches_name!(name(gpu), r"\bRTX\s*(?:20|30|40|50)\d\d")) =>
        {
            Some("Dlssg_for_sm86 需要 NVIDIA GeForce RTX 20–50 系列显卡。")
        }
        "native" | "feeder" | "renodx" | "optiscaler" if no_nvidia => {
            Some("此安装方式需要 NVIDIA 显卡运行 DLSS 神经渲染。已检测到的显示适配器均非 NVIDIA。")
        }
        _ => None,
    }
}

pub fn afmf_driver_mode(target: &Value, hardware: &Value) -> Option<&'static str> {
    let gpu = &hardware["gpu"];
    if target["launcherProtected"] == true
        || target["hasNativeFg"] != false
        || target["hasNativeDlssFg"] == true
        || gpu["nvidiaPresent"] != false
        || !matches_name!(
            hardware["os"].as_str().unwrap_or_default(),
            r"^Windows_NT 10\.0\b"
        )
    {
        return None;
    }
    if !(matches!(target["api"].as_str(), Some("opengl" | "vulkan"))
        || target["api"] == "dxgi"
            && matches!(
                target["apiLabel"].as_str(),
                Some("DirectX 11" | "DirectX 12")
            ))
    {
        return None;
    }
    static CARD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)\bRadeon(?:\s*(?:\(TM\)|™))?\s+(?:RX\s*([679])\d{3}(?:\s*(?:XTX|XT|GRE|M|S))?|[78]\d{2}M)\b").unwrap()
    });
    let result = CARD.captures(name(gpu))?;
    Some(if result.get(1).is_some_and(|v| v.as_str() == "6") {
        "afmf-fullscreen"
    } else {
        "afmf"
    })
}
