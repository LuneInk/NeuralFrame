//! Resolve the ordered list of pinned dependencies. Only a catalog lookup
//! may supply an optional sm86 build. No user-supplied URL is accepted here.
mod addons;
mod cache;
pub use addons::{prepare_addon, prepare_opti, validate_companion};
use anyhow::{Result, bail, ensure};
pub use cache::{Cache, transfer_size, valid};
use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub fn catalog() -> &'static Value {
    static CATALOG: LazyLock<Value> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../../src/core/runtime-catalog.json"))
            .expect("built-in runtime catalog")
    });
    &CATALOG
}

pub fn view_path(profile: &Path) -> PathBuf {
    static FINGERPRINT: LazyLock<String> = LazyLock::new(|| {
        let identities: Vec<_> = catalog()["packs"]
            .as_array()
            .expect("catalog packs")
            .iter()
            .map(|p| [&p["id"], &p["contentId"]])
            .collect();
        let encoded = serde_json::to_vec(&identities).expect("catalog identities");
        format!("{:x}", Sha256::digest(encoded))[..20].to_owned()
    });
    profile
        .join("component-library-v1")
        .join("runtime")
        .join("views")
        .join(&*FINGERPRINT)
}

#[derive(Debug, Clone)]
pub struct Missing {
    pub dependencies: Vec<String>,
    pub downloads: Vec<Value>,
}
impl Missing {
    pub fn new(dependencies: Vec<String>, downloads: Vec<Value>) -> Self {
        Self {
            dependencies,
            downloads,
        }
    }
    pub fn response(&self) -> Value {
        serde_json::json!({"ok":false,"code":"errRuntimeComponents","message":self.to_string(),
        "dependencies":self.dependencies,"downloads":self.downloads})
    }
}
impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("请先准备配套组件，已有缓存将优先复用。")
    }
}
impl std::error::Error for Missing {}
fn yes(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.),
        _ => true,
    }
}
fn enabled(v: &Value, key: &str) -> bool {
    v.get(key).is_some_and(|val| val != "off")
}

fn scene_xe(config: &Value) -> bool {
    static CLEAN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\((?:TM|R)\)|[™®]").unwrap());
    static OTHER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)\b(?:NVIDIA|GeForce|Quadro|TITAN|GTX)\b|\bRTX\s*(?:(?:20|30|40|50)\d{2}(?:\b|(?:Ti|Super|D|S)\b)|(?:PRO\b(?u:.*)Blackwell|A\d{4}|\d{4}\s+Ada)\b)").unwrap()
    });
    static AMD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i-u)\b(?:AMD|Radeon)\b").unwrap());
    static INTEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)\bIntel\b").unwrap());
    static ARC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i-u)\bArc\b").unwrap());
    static OLD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)\bRadeon\s+(?:RX\s*(?:[45]\d\d(?:X|XT)?\b|Vega\b)|(?:Pro\s+)?Vega\s+\d+\b|R[579]\s+M?\d{3}\b|HD\s*\d{4}\b|VII\b)").unwrap()
    });
    let name = CLEAN
        .replace_all(config["gpuName"].as_str().unwrap_or_default(), " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    config["nvidiaPresent"] == false
        && !OTHER.is_match(&name)
        && !OLD.is_match(&name)
        && (ARC.is_match(&name) || (AMD.is_match(&name) && !INTEL.is_match(&name)))
}
fn check_choices<'a>(items: &'a Value, allowed: &[&str], message: &str) -> Result<Vec<&'a str>> {
    let Some(list) = items.as_array() else {
        bail!("{message}")
    };
    let mut result = Vec::new();
    for v in list {
        let name = v.as_str().unwrap_or_default();
        ensure!(
            allowed.contains(&name) && !result.contains(&name),
            "{message}"
        );
        result.push(name);
    }
    Ok(result)
}
pub fn required(options: &Value) -> Result<Vec<String>> {
    let c = &options["config"];
    let graphics = &c["graphics"];
    let kind = options["kind"].as_str().unwrap_or_default();
    let route = options["route"].as_str().unwrap_or_default();
    let need_model = !yes(&options["customModel"]) && !yes(&options["modelDownload"]);
    let proxy = !yes(&options["reuseProxy"]);
    let modern = c["runtimeStack"] == "oct2026-310.9.16";
    let mut ids = Vec::<String>::new();
    let mut add = |name: &str| {
        if !ids.iter().any(|s| s == name) {
            ids.push(name.into())
        }
    };
    if kind == "restore" || route == "optifg" {
        return Ok(ids);
    }
    match route {
        "optiscaler" if kind == "optiscaler-acceleration" => add("sm86-043-bugfix2-stock"),
        "mfg-scene-feed" => {
            add("mfg-license");
            if scene_xe(c) && !yes(&graphics["intelPackageId"]) {
                add("xemfg-intel")
            }
        }
        "xemfg" | "xemfg-optiscaler" => {
            if !yes(&graphics["mfgPackageId"]) {
                add("mfg-universal")
            }
            add("mfg-license");
            if route == "xemfg" {
                if !yes(&graphics["intelPackageId"]) {
                    add("xemfg-intel")
                }
            } else if yes(&graphics["upgradeHost"]) {
                add("xemfg-opti-host")
            }
        }
        "sm86" | "sm86-delta" => {
            let Some(id) = options["validatedBuild"].as_str() else {
                bail!("所选 sm86 版本与当前路线不匹配。")
            };
            add(id);
            if !graphics["nativeRuntimes"].is_null() {
                for name in check_choices(
                    &graphics["nativeRuntimes"],
                    &["sr", "rr", "fg", "streamline"],
                    "原生运行库选择无效。",
                )? {
                    add(match name {
                        "sr" => "sm86-native-sr",
                        "rr" => "rr-modern",
                        "fg" => "sm86-native-fg",
                        _ => "sm86-native-streamline",
                    });
                }
            }
        }
        "anr" if yes(&graphics["neural"]) => {
            add("anr");
            add("renodx-nr");
            if need_model {
                add("nr-3108")
            }
            add(if modern { "sr-modern" } else { "sr-baseline" });
            add("localization");
            add("reshade");
        }
        "hud" => {
            add("localization");
            add("reshade");
        }
        "anr" | "anr-addon" => add(route),
        "encore" => {
            if proxy && !yes(&c["encorePackageId"]) {
                add("encore")
            }
            let encore = &c["encore"];
            let setting = |key: &str| {
                c.get(key)
                    .filter(|x| !x.is_null())
                    .or_else(|| encore.get(key))
                    .and_then(Value::as_str)
                    .unwrap_or("off")
            };
            let (fg, sr, nr) = if let Some(files) = encore.get("runtimeFiles") {
                let list =
                    check_choices(files, &["fg", "sr", "nr"], "Encore 配套运行库选择无效。")?;
                (
                    list.contains(&"fg"),
                    list.contains(&"sr"),
                    list.contains(&"nr"),
                )
            } else {
                let spatial = matches!(encore["upscaling"].as_str(), Some("mwsr" | "nis" | "fsr1"))
                    && setting("mfgMode") == "off"
                    && setting("neuralMode") == "off";
                (
                    !spatial,
                    encore["upscaling"] == "dlss",
                    !matches!(setting("neuralMode"), "off" | ""),
                )
            };
            if fg {
                add("sl-modern");
                add("fg-modern");
            }
            if sr && !yes(&options["reuseSr"]) {
                add("sr-modern")
            }
            if nr && need_model {
                add("nr-3108")
            }
        }
        "wuwa-proxy" => {
            if proxy && !yes(&c["mfgPackageId"]) {
                add("mfg-universal")
            }
            if proxy || c.get("mfgPackageId").is_some() {
                add("mfg-license")
            }
            if enabled(c, "neuralMode") && need_model {
                add("nr-3108")
            }
        }
        _ => {
            static BLACKWELL: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"(?i-u)\bRTX\s*50\d{2}|\bblackwell\b|\bGB20\d").unwrap()
            });
            let modern = modern
                || (!yes(&c["runtimeStack"])
                    && (c["hardwareProfile"] == "rtx50_desktop"
                        || BLACKWELL.is_match(c["gpuName"].as_str().unwrap_or_default())));
            let scan = &options["scan"];
            let target = if yes(&options["target"]) {
                &options["target"]
            } else {
                &scan["chosen"]
            };
            let nr = kind == "install" || enabled(c, "neuralMode");
            let mfg = kind == "enhanced"
                && enabled(c, "mfgMode")
                && (!yes(target)
                    || (target["bitness"] == 64
                        && (target["api"] == "vulkan"
                            || (target["api"] == "dxgi" && target["apiLabel"] == "DirectX 12"))));
            if nr || mfg {
                add("localization")
            }
            if nr {
                if need_model {
                    add("nr-3108")
                }
                if route != "optiscaler" {
                    add(if modern { "sr-modern" } else { "sr-baseline" });
                    if route == "renodx" {
                        let host = scan["streamlineFiles"].as_array().is_some_and(|files| {
                            files.iter().any(|f| {
                                f["name"]
                                    .as_str()
                                    .is_some_and(|s| s.eq_ignore_ascii_case("sl.interposer.dll"))
                                    && !yes(&f["featureMismatch"])
                                    && f.get("bitness") == target.get("bitness")
                            })
                        });
                        if !host || (kind == "install" && yes(&scan["install"])) {
                            add("sl-baseline")
                        }
                    }
                    add("renodx-nr");
                    add("reshade");
                }
                if route == "feeder" {
                    add("feeder");
                    add("sr-baseline")
                }
                if route == "renodx" {
                    add("renodx-multipass")
                }
            }
            if mfg {
                let mfg_route = if yes(&options["mfgRoute"]) {
                    options["mfgRoute"].as_str()
                } else {
                    Some(route)
                };
                let opti = c["backend"] == "mfg-unlocker-asi"
                    || (c["backend"] != "renodx-mfgunlock" && mfg_route == Some("optiscaler"));
                add(if opti {
                    "mfg-optiscaler-170"
                } else {
                    "mfg-renodx"
                });
                if opti {
                    add("mfg-license")
                }
                if opti && nr && route != "optiscaler" {
                    add("mfg-renodx")
                }
                add(if modern { "fg-modern" } else { "fg-baseline" });
                if !opti {
                    add("reshade")
                }
            }
        }
    }
    Ok(ids)
}
