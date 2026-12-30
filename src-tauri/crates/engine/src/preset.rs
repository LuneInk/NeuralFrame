//! Portable v1 preset boundary. Only validated route-owned settings and build
//! evidence derived from those settings may be imported or written to disk.
use anyhow::{Result, bail, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::LazyLock};

pub const MAX: usize = 160 * 1024;
const SIZE: &str = "预设文件超过大小限制";
const INVALID_BUILD: &str = "预设组件信息无效";
const SCHEMA: &str = "neuralframe-game-preset";
const CLASSIC: [&str; 4] = ["native", "feeder", "renodx", "optiscaler"];
const GRAPHICS: [&str; 8] = [
    "anr",
    "anr-addon",
    "sm86",
    "sm86-delta",
    "xemfg",
    "xemfg-optiscaler",
    "optifg",
    "mfg-scene-feed",
];
const PRIVATE: [&str; 10] = [
    "dir",
    "directory",
    "exePath",
    "path",
    "file",
    "filePath",
    "token",
    "activity",
    "logs",
    "diagnosticLogging",
];
static BUILDS: LazyLock<HashSet<(String, String)>> = LazyLock::new(|| {
    let catalog = crate::runtime::catalog();
    catalog["packs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| Some((p["component"].as_str()?.into(), p["id"].as_str()?.into())))
        .collect()
});

fn string<'a>(v: &'a Value, label: &str, n: usize) -> Result<&'a str> {
    let s = v.as_str().unwrap_or_default().trim();
    ensure!(
        !s.is_empty() && s.encode_utf16().count() <= n,
        "{label}无效"
    );
    Ok(s)
}
fn inspect(value: &Value, depth: usize) -> Result<()> {
    ensure!(depth <= 12, "预设嵌套层级过深");
    match value {
        Value::String(s) => ensure!(s.encode_utf16().count() <= 4096, "预设文本过长"),
        Value::Array(a) => {
            ensure!(a.len() <= 256, "预设列表过长");
            for v in a {
                inspect(v, depth + 1)?
            }
        }
        Value::Object(map) => {
            for (key, v) in map {
                ensure!(
                    !PRIVATE.contains(&key.as_str()),
                    "预设包含不允许导出的字段：{key}"
                );
                ensure!(
                    !matches!(key.as_str(), "__proto__" | "prototype" | "constructor"),
                    "预设包含无效字段"
                );
                inspect(v, depth + 1)?;
            }
        }
        _ => (),
    }
    Ok(())
}
fn valid_id(s: &str) -> bool {
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("(?i-u)(github_pat_|gh[pousr]_)[a-z0-9_]{16,}").unwrap());
    s.len() <= 160
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
        && !TOKEN.is_match(s)
}
fn choice(v: &Value, allowed: &str) -> bool {
    v.as_str()
        .is_some_and(|s| allowed.split('|').any(|a| a == s))
}
fn unique(v: &Value, allowed: &str) -> bool {
    let mut seen = HashSet::new();
    v.as_array().is_some_and(|a| {
        a.iter()
            .all(|item| choice(item, allowed) && seen.insert(item.as_str()))
    })
}
fn number(v: &Value, lo: f64, hi: f64, integer: bool) -> bool {
    v.as_f64()
        .is_some_and(|x| (lo..=hi).contains(&x) && (!integer || x.fract() == 0.))
}

fn field(name: &str, v: &Value, section: &str, route: &str, extended: bool) -> Option<bool> {
    let pass = match name {
        "neuralMode" => choice(v, "off|legacy|latest_compatible"),
        "neuralModelId" => v.as_str().is_some_and(valid_id),
        "mfgMode" => {
            choice(v, "off|x2|x3|x4|x5|x6") || (section == "draft" && choice(v, "dynamic|follow"))
        }
        "resourcePreset" => choice(v, "auto|saving|full"),
        "hardwareProfile" => choice(v, "rtx40_laptop|rtx40_desktop|rtx50_desktop"),
        "runtimeStack" => choice(v, "baseline-310.9.1|oct2026-310.9.16"),
        "hdrCompatibility" | "characterMask" | "sceneCut" | "neural" | "resetNeuralTuning"
        | "componentsComplete" => v.is_boolean(),
        "mfgPackageId" | "intelPackageId" | "encorePackageId" => {
            v == "" || v.as_str().is_some_and(valid_id)
        }
        "model" => number(v, 0., 2., true),
        "structure" | "tone" => number(v, 0., 2., false),
        "character" => number(v, -1., 2., false),
        "runtimeFiles" => unique(v, "fg|sr|nr"),
        "upscaling" => choice(v, "off|dlss|mwsr|nis|fsr1"),
        "spatialSharpness" => number(v, 0., 100., true),
        "spatialAa" => choice(v, "off|smaa|fxaa"),
        "spatialAaPlacement" => choice(v, "before|after"),
        "spatialAaQuality" => choice(v, "low|medium|high|ultra"),
        "motion" => choice(v, "game|encore|shader|quality|fast"),
        "nrResolution" => choice(
            v,
            "render|output|quality|balanced|performance|ultra-performance|custom",
        ),
        "nrScale" | "dlssCustomScale" => number(v, 33., 100., true),
        "nrPasses" => number(v, 1., 4., true),
        "nrPass1Placement" | "nrPass2Placement" | "nrPass3Placement" | "nrPass4Placement" => {
            choice(v, "inherit|before-sr|after-sr|present")
        }
        "dlssRenderScale" => choice(
            v,
            "game|dlaa|ultra|quality|balanced|performance|ultra-performance|custom",
        ),
        "multiplier" => number(v, if route == "sm86-delta" { 1. } else { 2. }, 6., true),
        "xeMode" => choice(v, "auto|compatibility"),
        "buildId" => v.is_string(),
        "srMode" => {
            choice(v, "Off|M-INT8|L-INT8|M-FP16|L-FP16")
                || (extended && choice(v, "Auto-PERF|Auto-INT8|M-PERF|L-PERF"))
        }
        "dlssQuality" | "xessQuality" => choice(v, "Quality|Performance"),
        "rrMode" => choice(v, "Off|Mixed|Performance"),
        "engine" => choice(v, "DLSS|XeSS"),
        "nativeRuntimes" => unique(v, "sr|rr|fg|streamline"),
        _ => return None,
    };
    Some(pass)
}
fn fields(source: &Value, name: &str, keys: &str, route: &str, extended: bool) -> Result<Value> {
    let mut result = json!({});
    let mut input = if name.is_empty() {
        source.clone()
    } else {
        source[name].clone()
    };
    ensure!(input.is_object(), "预设参数无效：{name}");
    if matches!(name, "draft" | "encore") {
        let pinned = source["components"]["dlss-nr"]
            .as_str()
            .is_some_and(|s| !s.is_empty());
        if input["neuralMode"] == "oct2026_faster" {
            input["neuralMode"] = json!("latest_compatible");
            if !pinned && input.get("neuralModelId").is_none() {
                input["neuralModelId"] = json!("310.8.SF-v2")
            }
        }
        if input["neuralModelId"] == "310.9.16-oct2026" {
            input["neuralModelId"] = json!("310.8.SF-v2")
        }
        if !pinned && input["neuralMode"] == "legacy" && input.get("neuralModelId").is_none() {
            input["neuralModelId"] = json!("310.8.0-RTX40")
        }
    }
    for key in keys.split_whitespace() {
        if let Some(v) = input.get(key) {
            let prefix = if name.is_empty() {
                String::new()
            } else {
                format!("{name}.")
            };
            ensure!(
                field(key, v, name, route, extended) == Some(true),
                "预设参数无效：{prefix}{key}"
            );
            if name == "draft"
                && matches!(route, "wuwa-proxy" | "optiscaler")
                && matches!(key, "runtimeStack" | "hdrCompatibility")
            {
                continue;
            }
            result[key] = v.clone();
        }
    }
    Ok(result)
}
fn settings(route: &str, source: &Value) -> Result<Value> {
    let classic = CLASSIC.contains(&route) || matches!(route, "streamline" | "wuwa-proxy");
    ensure!(
        classic || route == "encore" || GRAPHICS.contains(&route),
        "此预设的配置路线尚不受支持"
    );
    ensure!(source.is_object(), "预设参数为空");
    inspect(source, 0)?;
    ensure!(
        source.to_string().encode_utf16().count() <= 128 * 1024,
        "预设超过 128 KB 限制"
    );
    let mut result = json!({});
    let mut top = String::new();
    if classic {
        if source.get("draft").is_some() {
            result["draft"] = fields(
                source,
                "draft",
                "neuralMode mfgMode neuralModelId resourcePreset hardwareProfile runtimeStack hdrCompatibility",
                route,
                false,
            )?;
        }
        top.push_str("resetNeuralTuning ");
        if matches!(route, "streamline" | "wuwa-proxy") {
            if source.get("mfgAdvanced").is_some() {
                result["mfgAdvanced"] = fields(
                    source,
                    "mfgAdvanced",
                    "model structure tone character characterMask",
                    route,
                    false,
                )?;
            }
            top.push_str("mfgPackageId ");
        }
    } else if route == "encore" {
        if source.get("encore").is_some() {
            result["encore"] = fields(
                source,
                "encore",
                "neuralMode neuralModelId runtimeFiles mfgMode upscaling spatialSharpness spatialAa spatialAaPlacement spatialAaQuality motion nrResolution nrScale nrPasses nrPass1Placement nrPass2Placement nrPass3Placement nrPass4Placement dlssRenderScale dlssCustomScale",
                route,
                false,
            )?;
        }
        top.push_str("encorePackageId ");
    } else if let Some(g) = source.get("graphics")
        && route != "optifg"
    {
        let mut extended = false;
        let mut keys = String::from("multiplier ");
        match route {
            "xemfg-optiscaler" => keys = "mfgPackageId".into(),
            "anr-addon" => keys.push_str("sceneCut"),
            "anr" => keys.push_str("sceneCut neural"),
            "xemfg" => keys.push_str("xeMode mfgPackageId intelPackageId"),
            "mfg-scene-feed" => keys.push_str("mfgPackageId intelPackageId"),
            "sm86" | "sm86-delta" => {
                let id = if g["buildId"].is_null() {
                    route
                } else {
                    g["buildId"].as_str().unwrap_or_default()
                };
                let patch = id
                    .strip_prefix(&format!("{route}-patch-"))
                    .is_some_and(|h| {
                        h.len() == 64
                            && h.bytes()
                                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    });
                ensure!(
                    patch || BUILDS.contains(&(route.into(), id.into())),
                    "所选 sm86 版本与当前路线不匹配。"
                );
                extended = id != route && id != "sm86-042-stock";
                keys.push_str("buildId srMode ");
                if extended {
                    keys.push_str("dlssQuality xessQuality rrMode ")
                }
                keys.push_str("engine nativeRuntimes");
            }
            _ => (),
        }
        let checked = fields(source, "graphics", &keys, route, extended)?;
        ensure!(
            checked["engine"] != "XeSS" || checked["multiplier"].as_f64().unwrap_or(0.) <= 4.,
            "预设参数无效：graphics.multiplier"
        );
        if route != "xemfg-optiscaler" || checked != json!({}) {
            result["graphics"] = checked
        }
    }
    if !top.is_empty() {
        result.as_object_mut().unwrap().extend(
            fields(source, "", &top, route, false)?
                .as_object()
                .unwrap()
                .clone(),
        );
    }
    if let Some(components) = source.get("components") {
        let Some(map) = components.as_object() else {
            bail!("预设参数无效：components")
        };
        for (k, v) in map {
            ensure!(valid_id(k), "预设参数无效：components");
            ensure!(
                v == "" || v.as_str().is_some_and(valid_id),
                "预设参数无效：components.{k}"
            );
        }
        result["components"] = components.clone();
        if let Some(v) = source.get("componentsComplete") {
            ensure!(v.is_boolean(), "预设参数无效：componentsComplete");
            result["componentsComplete"] = v.clone();
        }
    }
    Ok(result)
}
fn digest(v: &Value) -> Result<String> {
    let s = v.as_str().unwrap_or_default();
    ensure!(
        s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()),
        INVALID_BUILD
    );
    Ok(s.to_ascii_lowercase())
}
fn builds(route: &str, settings: &Value, input: &Value) -> Result<Vec<Value>> {
    static VERSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i-u)^[a-z0-9][a-z0-9 ._+()-]{0,79}$").unwrap());
    static FILE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)^[a-z0-9][a-z0-9._+-]{0,94}\.(?:dll|asi|addon32|addon64|zip)$").unwrap()
    });
    static SECRET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("(?i-u)github_pat_|gh[pousr]_|token|secret").unwrap());
    let Some(entries) = input.as_array().filter(|a| a.len() <= 32) else {
        bail!(INVALID_BUILD)
    };
    let mut allowed = HashSet::new();
    let mut add = |kind: &str, component: &str, id: &Value| {
        if let Some(s) = id.as_str().filter(|s| !s.is_empty()) {
            allowed.insert((kind.to_owned(), component.to_owned(), s.to_owned()));
        }
    };
    if let Some(map) = settings["components"].as_object() {
        for (key, v) in map {
            add("package", key, v)
        }
    }
    add("package", "encore", &settings["encorePackageId"]);
    add("package", "mfg-universal", &settings["mfgPackageId"]);
    add(
        "package",
        "mfg-universal",
        &settings["graphics"]["mfgPackageId"],
    );
    add(
        "package",
        "xemfg-intel",
        &settings["graphics"]["intelPackageId"],
    );
    if route.starts_with("sm86") {
        add("runtime", route, &settings["graphics"]["buildId"])
    }
    let mut result = Vec::new();
    for item in entries {
        let key = |k: &str| item[k].as_str().unwrap_or_default().to_owned();
        let id = (key("kind"), key("component"), key("packageId"));
        ensure!(allowed.remove(&id), INVALID_BUILD);
        let mut row = json!({"kind":id.0,"component":id.1,"packageId":id.2});
        if let Some(v) = item.get("version") {
            let s = v.as_str().unwrap_or_default();
            ensure!(
                VERSION.is_match(s) && !SECRET.is_match(s) && s.bytes().any(|b| b.is_ascii_digit()),
                INVALID_BUILD
            );
            row["version"] = v.clone();
        }
        if let Some(v) = item.get("archiveSha256") {
            ensure!(id.0 == "runtime", INVALID_BUILD);
            row["archiveSha256"] = json!(digest(v)?);
        }
        if let Some(v) = item.get("files") {
            let Some(files) = v.as_array().filter(|a| a.len() <= 24) else {
                bail!(INVALID_BUILD)
            };
            let mut names = HashSet::new();
            let mut items = Vec::new();
            for file in files {
                let name = file["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                ensure!(
                    FILE.is_match(&name) && !SECRET.is_match(&name) && names.insert(name.clone()),
                    INVALID_BUILD
                );
                items.push(json!({"name":name,"sha256":digest(&file["sha256"])?}));
            }
            row["files"] = json!(items);
        }
        result.push(row);
    }
    Ok(result)
}

pub fn parse(bytes: &[u8]) -> Result<Value> {
    ensure!(bytes.len() <= MAX, SIZE);
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!("预设文件不是有效 JSON"))?;
    ensure!(
        value["schema"] == SCHEMA && value["version"].as_f64() == Some(1.),
        "预设格式或版本不受支持"
    );
    let route = string(&value["route"], "配置路线", 64)?;
    let name = string(&value["name"], "预设名称", 80)?;
    let game = string(&value["gameName"], "游戏名称", 160)?;
    let created = string(&value["createdAt"], "创建时间", 40)?;
    let sanitized = settings(route, &value["settings"])?;
    let mut preset = json!({"schema":SCHEMA,"version":1,"name":name,"gameName":game,"route":route,"createdAt":created,"settings":sanitized});
    if let Some(input) = value.get("builds") {
        let rows = builds(route, &sanitized, input)?;
        if !rows.is_empty() {
            preset["builds"] = json!(rows)
        }
    }
    Ok(preset)
}
pub fn encode(preset: &Value) -> Result<String> {
    let pretty = serde_json::to_string_pretty(preset)? + "\n";
    if pretty.len() <= MAX {
        return Ok(pretty);
    }
    let compact = preset.to_string();
    ensure!(compact.len() <= MAX, SIZE);
    Ok(compact)
}
