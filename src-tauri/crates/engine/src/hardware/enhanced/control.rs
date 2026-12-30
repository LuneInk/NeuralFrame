//! The native MFG loader accepts a flat UTF-8 JSON object with unique,
//! unescaped keys. Re-encoding arbitrary JSON would hide unsupported input.
use anyhow::{Result, bail, ensure};
use regex::Regex;
use serde_json::Value;
use std::{fs, path::Path, sync::LazyLock};

pub const CONTROL: &str = "RTXMFG-Universal.json";
pub const MOD_CONTROL: &str = "MFG-Unlocker/RTXMFG-Universal.json";
pub const UI: &str = "RTX40MFG-UI.ini";
pub const MOD_UI: &str = "MFG-Unlocker/RTX40MFG-UI.ini";
const LIMIT: usize = 4096;

pub fn parse(bytes: &[u8], label: &str) -> Result<Value> {
    static KEYS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""((?:[^"\\]|\\.)*)"\s*(:)?"#).unwrap());
    ensure!(
        bytes.len() <= LIMIT,
        "{label} 超出上游配置格式或 4096 字节限制。"
    );
    let invalid = || anyhow::anyhow!("{label} 不是有效的 UTF-8 JSON 配置。");
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let data: Value = serde_json::from_str(text).map_err(|_| invalid())?;
    let mut keys = 0;
    let mut escaped = false;
    for cap in KEYS.captures_iter(text).filter(|c| c.get(2).is_some()) {
        keys += 1;
        escaped |= cap[1].contains('\\');
    }
    ensure!(
        !escaped
            && data.as_object().is_some_and(|entries| keys == entries.len()
                && entries.values().all(|v| !v.is_array() && !v.is_object())),
        "{label} 包含上游不支持的配置字段。"
    );
    Ok(data)
}

pub fn read(file: &Path, label: &str) -> Result<Option<Value>> {
    let stat = match file.symlink_metadata() {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(
        stat.is_file() && !crate::storage::is_redirect(&stat) && stat.len() <= LIMIT as u64,
        "{label} 超出上游配置格式或 4096 字节限制。"
    );
    parse(&fs::read(file)?, label).map(Some)
}

pub fn validate(data: &Value, allow_xemfg_off: bool, label: &str) -> Result<()> {
    let valid = |value: &Value, min: u64| {
        value
            .as_f64()
            .is_some_and(|v| v.fract() == 0.0 && v >= min as f64 && v <= 6.0)
    };
    if !valid(&data["multiplier"], 1)
        || data.get("followGame").is_some_and(|v| !v.is_boolean())
        || data.get("mode").is_some_and(|v| {
            !(matches!(v.as_str(), Some("fixed" | "dynamic"))
                || (data["followGame"] == true && v == "follow"))
        })
        || data.get("dlss5").is_some_and(|v| !v.is_boolean())
    {
        bail!("{label} 的通用倍率或模式无效。");
    }
    for key in ["xemfgStandalone", "xemfgDynamic"] {
        if data
            .get(key)
            .is_some_and(|v| !matches!(v.as_f64(), Some(0.0 | 1.0)))
        {
            bail!("{label} 的 {key} 需要为 0 或 1。");
        }
    }
    let min = if allow_xemfg_off { 1 } else { 2 };
    if data.get("xemfgFrames").is_some_and(|v| !valid(v, min)) {
        bail!("{label} 的 xemfgFrames 需要为 {min}–6。");
    }
    Ok(())
}

pub fn serialize(data: &Value, label: &str) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(data)?;
    bytes.push(b'\n');
    ensure!(bytes.len() <= LIMIT, "{label} 超出上游 4096 字节限制。");
    Ok(bytes)
}
