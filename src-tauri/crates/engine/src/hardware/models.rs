//! DLSS NR identities and GPU compatibility. Names and directory versions
//! are not evidence of a model. Only verified content can supply an ID.
mod binary;
mod local;
pub use binary::{inspect, inspect_buffer};
pub use local::{import, index, list};

use super::video::architecture;
use serde_json::{Value, json};
use std::{path::Path, sync::LazyLock};

pub(super) static CATALOG: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../../src/core/neural-catalog.json"))
        .expect("embedded NR model catalog")
});

pub fn catalog() -> &'static [Value] {
    CATALOG["models"].as_array().expect("model catalog")
}

pub fn normalize(id: &str) -> &str {
    if id == "310.9.16-oct2026" {
        "310.8.SF-v2"
    } else {
        id
    }
}

pub fn matches(model: &Value, requested: &str) -> bool {
    let id = normalize(requested);
    if id.is_empty() {
        return false;
    }
    let model_id =
        text(&model["modelId"]).unwrap_or_else(|| text(&model["id"]).unwrap_or_default());
    id == model_id
        || text(&model["sha256"]).is_some_and(|sha| {
            [8, 12]
                .iter()
                .any(|n| id == format!("custom-{}", sha.chars().take(*n).collect::<String>()))
        })
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}

pub fn compatibility(model: &Value, name: &str) -> Value {
    let gpu = architecture(name);
    let archs = model["architectures"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let family = gpu["family"].as_str().unwrap_or_default();
    let (compatible, status, badge, reason) = if let Some(sm) = text(&gpu["sm"]) {
        if !archs.contains(&gpu["sm"]) {
            let architectures = archs
                .iter()
                .map(|v| match v {
                    Value::Null => String::new(),
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", sm_");
            let list = if architectures.is_empty() {
                "无"
            } else {
                &architectures
            };
            (
                false,
                "incompatible",
                "不兼容",
                format!(
                    "该模型仅包含 [sm_{list}] 架构核函数，缺少当前显卡 {name} 所需的 {family} (sm_{sm}) 核函数；强行加载会触发 NGX Feature 18 创建失败 (0xbad00001)。"
                ),
            )
        } else if model["sha256"] == catalog()[0]["sha256"] {
            (
                true,
                "verified",
                "架构匹配（需游戏验证）",
                format!(
                    "已匹配内置文件哈希与 sm_{sm} ({family}) CUDA 架构；这只是文件检查，实际加载与画质需在游戏中验证。"
                ),
            )
        } else {
            (
                true,
                "experimental",
                "实验性支持",
                format!(
                    "模型包含 sm_{sm} ({family}) CUDA Fatbin 核函数，与 {name} 架构匹配；实际运行效果尚需验证。"
                ),
            )
        }
    } else {
        (
            false,
            "untested",
            "尚未测试",
            if name.is_empty() {
                "未检测到显卡，无法判断模型兼容性。".to_owned()
            } else {
                format!("未能识别当前显卡 ({name}) 的 CUDA SM 架构代号")
            },
        )
    };
    json!({"compatible":compatible,"status":status,"badge":badge,"gpu":gpu,"reason":reason})
}

pub struct Error {
    pub code: &'static str,
    pub message: String,
    pub details: Option<Box<Value>>,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for Error {}

pub(crate) static UNLOCKERS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../../src/core/mfg-unlockers.json"))
        .expect("MFG catalog")
});
pub fn describe(profile: &Path, payload: &Path, gpu: &Value, requested: &Value) -> Result<Value> {
    let selected = json!({"requestedProfile":requested});
    let (id, _) = super::policy::select(&selected, gpu);
    let models = list(
        Some(payload),
        Some(profile),
        text(&gpu["name"]).unwrap_or_default(),
    )?;
    Ok(
        json!({"ok":true,"models":models,"runtimeStacks":CATALOG["runtimeStacks"],"unlockers":&*UNLOCKERS,
        "hardwareProfile":id,"hardwareProfiles":&*super::PROFILES}),
    )
}

impl Error {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

fn download(id: &str, expected: Option<&str>, name: &str) -> Result<Value> {
    let Some(model) = catalog().iter().find(|model| {
        model["id"] == normalize(id)
            && model["downloadId"].is_string()
            && expected.is_none_or(|sha| model["sha256"] == sha)
    }) else {
        return Ok(Value::Null);
    };
    let check = compatibility(model, name);
    if check["compatible"] != true {
        return Err(Error::new(
            "errModelGpuIncompatible",
            check["reason"].as_str().unwrap_or_default(),
        ));
    }
    Ok(model.clone())
}

/// Private Node worker entry point. The desktop only exposes the read-only
/// catalog with paths derived from trusted app state.
pub fn action(operation: &str, data: &Value) -> Result<Value> {
    let gpu = data["gpuName"].as_str().unwrap_or_default();
    let file = Path::new(data["filePath"].as_str().unwrap_or_default());
    let id = data["id"].as_str().unwrap_or_default();
    let expected = text(&data["expectedSha256"]);
    let profile = text(&data["userDataDir"]).map(Path::new);
    let payload = text(&data["payloadDir"]).map(Path::new);
    let required_profile = || profile.ok_or_else(|| Error::new("EINVAL", "无效的用户目录"));
    match operation {
        "list" => Ok(Value::Array(list(payload, profile, gpu)?)),
        "index" => Ok(Value::Array(index(required_profile()?)?)),
        "import" => import(file, required_profile()?, &data["meta"]),
        "describe" => describe(
            required_profile()?,
            payload.unwrap_or_else(|| Path::new("")),
            &data["gpu"],
            &data["requestedProfile"],
        ),
        "inspect" => Ok(inspect(file, data["fresh"] == true)),
        "compatibility" => Ok(compatibility(&data["model"], gpu)),
        "download" => download(id, expected, gpu),
        "matches" => Ok(matches(&data["model"], id).into()),
        "select" => Ok(json!(data["models"].as_array().and_then(|items| {
            items.iter().position(|model| {
                model["availableOnDisk"] == true
                    && matches(model, id)
                    && expected.is_none_or(|sha| model["sha256"] == sha)
            })
        }))),
        _ => Err(Error::new("EINVAL", "未知的模型操作")),
    }
}
