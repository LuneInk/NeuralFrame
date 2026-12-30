//! Historical evidence only. None of these files identify a running session.
use super::relative;
use crate::hardware::adapters::has;
use crate::hardware::telemetry::{display, number, truthy};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::LazyLock,
};

fn dirs(root: &Path, exe: Option<&Path>, bridge: bool) -> Vec<PathBuf> {
    let mut result = Vec::new();
    for item in [
        exe.map(Path::to_owned),
        Some(root.to_owned()),
        exe.filter(|_| bridge).map(|p| p.join("host64")),
    ]
    .into_iter()
    .flatten()
    {
        if !result.contains(&item) {
            result.push(item);
        }
    }
    result
}

pub(crate) fn tail(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let len = size.min(256 * 1024);
    file.seek(SeekFrom::Start(size - len)).ok()?;
    let mut bytes = vec![0; len as usize];
    file.read_exact(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn neural(root: &Path, exe: Option<&Path>) -> Value {
    static MODEL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)[A-Za-z]:\\[^\r\n"]*?nvngx_dlssnr\.dll"#).unwrap());
    let mut errors = Vec::new();
    let (mut initialized, mut evaluated) = (false, false);
    let mut loaded = None;
    for dir in dirs(root, exe, true) {
        for name in [
            "ReShade.log",
            "dlss5-feed.log",
            "dlss5-feed-host.log",
            "OptiScaler.log",
        ] {
            let file = dir.join(name);
            let Some(text) = tail(&file) else {
                continue;
            };
            if has!(&text, r"0xbad00001") {
                errors.push(json!({"file":relative(root,&file),"code":"0xBAD00001 (NVSDK_NGX_Result_FAIL_FeatureNotSupported)",
                    "message":"NGX Feature 18 (DLSS 5 神经渲染) 初始化失败：当前模型的 CUDA Fatbin 不支持该显卡架构或被驱动拦截。"}));
            }
            if has!(
                &text,
                r"Failed to load nvngx_dlssnr\.dll|errNoNeuralRuntime"
            ) {
                errors.push(json!({"file":relative(root,&file),"code":"DLL_LOAD_FAILED",
                    "message":"消费者插件未能加载 nvngx_dlssnr.dll。"}));
            }
            initialized |= has!(
                &text,
                r"DLSSNR.*initialized|Neural Rendering.*active|CreateFeature.*18.*succeeded|dlss5-feed.*connected|NR runtime loaded|NR-VERDICT.*state=ENGAGED"
            );
            evaluated |= has!(
                &text,
                r"EvaluateFeature.*18|dlss5-feed.*frame\s+\d+|DLSSNR.*Evaluate|NR-VERDICT.*evals=[1-9]\d*"
            );
            if let Some(found) = MODEL.find(&text) {
                loaded = Some(found.as_str().to_owned());
            }
        }
    }
    json!({"initialized":initialized,"evaluatedFrames":evaluated,"loadedDllPath":loaded,"hasErrors":!errors.is_empty(),"errors":errors})
}

pub fn mfg(root: &Path, exe: Option<&Path>) -> Value {
    static EFFECTIVE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:effective|active|observed)\s*multiplier\s*[:=]\s*([0-9]+)x?").unwrap()
    });
    static REQUESTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:ForceMultiplier|requested\s*multiplier)\s*[:=]\s*([0-9]+)x?").unwrap()
    });
    static PRESENTED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)presented(?:\s*frames)?\s*[:=]\s*([0-9]+)").unwrap());
    let (mut provider, mut temporal, mut blackwell) = (false, false, false);
    let (mut requested, mut effective, mut status) = (None, None, None);
    let mut presented = 0.0_f64;
    let mut errors = Vec::new();
    let mut sources = Vec::new();
    for dir in dirs(root, exe, false) {
        let log = dir.join("ReShade.log");
        if let Some(text) = tail(&log) {
            if has!(&text, r"MFGUnlock|renodx-mfgunlock") {
                sources.push(relative(root, &log));
            }
            provider |= has!(
                &text,
                r"verified mapped DLSS-G provider|PopulateParameters.*patched|0x1B0.*applied|DLSS-G provider verified"
            );
            temporal |= has!(
                &text,
                r"temporal fix applied|slot-9 temporal|reconstructed-fatbin.*applied"
            );
            blackwell |= has!(
                &text,
                r"Blackwell framework-kernel.*active|BlackwellFrameworkKernels.*applied"
            );
            let last = |pattern: &Regex| {
                pattern
                    .captures_iter(&text)
                    .last()
                    .and_then(|m| m[1].parse::<f64>().ok())
            };
            effective = last(&EFFECTIVE).or(effective);
            requested = last(&REQUESTED).or(requested);
            presented = presented.max(last(&PRESENTED).unwrap_or_default());
            if has!(
                &text,
                r"unknown provider.*failing closed|patch failed|incompatible DLSS-G"
            ) {
                errors.push("MFGAdaUnlock-RenoDx 报告当前 nvngx_dlssg.dll 指纹未知或内存补丁未应用 (Fail-Closed)。".to_owned());
            }
        }
        for parent in [dir.join("MFG-Unlocker"), dir] {
            let file = parent.join("RTXMFG-Universal.status.json");
            let Some(value) = fs::read(&file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            else {
                continue;
            };
            sources.push(relative(root, &file));
            if value.is_null() {
                continue;
            }
            provider |= truthy(&value["providerVerified"]) || truthy(&value["patched"]);
            temporal |= truthy(&value["temporalFixApplied"]) || truthy(&value["temporalPatched"]);
            effective = number(&value["effectiveMultiplier"])
                .filter(|v| *v >= 2.0)
                .or(effective);
            requested = number(&value["requestedMultiplier"])
                .filter(|v| *v >= 2.0)
                .or(requested);
            presented = presented.max(number(&value["presentedFrames"]).unwrap_or_default());
            if truthy(&value["dlssgStatus"]) {
                status = Some(display(value.get("dlssgStatus")));
            }
            if truthy(&value["error"]) {
                errors.push(display(value.get("error")));
            }
            break;
        }
    }
    json!({"verifiedActive":false,"providerVerified":provider,"temporalFixApplied":temporal,
        "blackwellKernelsActive":blackwell,"requestedMultiplier":requested,"effectiveMultiplier":effective,
        "presentedFrames":presented,"dlssgStatus":status,"logSources":sources,"errors":errors})
}
