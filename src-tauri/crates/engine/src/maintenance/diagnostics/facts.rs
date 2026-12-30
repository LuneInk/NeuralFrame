//! Flatten only known environment and deployment fields. A shareable
//! summary is constructed independently and never contains raw log data.
use super::*;
use crate::storage::backend::COMPONENT_ROUTES;
use std::fmt::Write;

const STATES: &[&str] = &["enabled", "disabled", "unknown"];
const KINDS: &[&str] = &["integrated", "discrete", "virtual", "basic", "unknown"];
const RUNTIMES: &[&str] = &["available", "missing", "unknown"];
const ISSUES: &[&str] = &["missing", "changed", "unreadable", "notWritable"];
const PHASES: &[&str] = &["preflight", "beforeCommit", "afterCommit"];
const OUTCOMES: &[&str] = &[
    "notStarted",
    "rolledBack",
    "recoveryPending",
    "changedAfterCommit",
];
const ROUTES: &[&str] = &[
    "native",
    "feeder",
    "optiscaler",
    "renodx",
    "encore",
    "wuwa-proxy",
    "hud",
];
const APIS: &[&str] = &[
    "ddraw",
    "DirectDraw",
    "d3d8",
    "DirectX 8",
    "d3d9",
    "DirectX 9",
    "d3d10",
    "DirectX 10",
    "d3d11",
    "DirectX 11",
    "d3d12",
    "DirectX 12",
    "dxgi",
    "vulkan",
    "Vulkan",
    "opengl",
    "OpenGL",
];
const CODES: &[&str] = &[
    "errDeploymentVerification",
    "errNoWriteAccess",
    "errPrerequisite",
    "errPreviewChanged",
    "errBackendRecovery",
    "errBackupInvalid",
    "errRecoveryProcess",
    "errExternalOwnership",
    "errVersionLocked",
    "EACCES",
    "EPERM",
    "EROFS",
    "EBUSY",
    "ETXTBSY",
];

fn one_of<'a>(value: &'a Value, allowed: &[&str]) -> &'a str {
    value
        .as_str()
        .filter(|v| allowed.contains(v))
        .unwrap_or("unknown")
}
fn tested<'a>(value: &'a str, pattern: &Regex, fallback: &'a str) -> &'a str {
    if pattern.is_match(value) {
        value
    } else {
        fallback
    }
}
fn cut(value: &str, max: usize) -> String {
    let mut units = 0;
    value
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect()
}
pub(super) fn line(value: &str, max: usize) -> String {
    let compact = value
        .split(|c: char| c.is_ascii_control() || c.is_whitespace() || c == '\u{feff}')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    cut(&compact, max)
}
fn safe_basename(rel: &Value) -> String {
    let clean = text(rel).replace(|c: char| c.is_ascii_control(), "");
    let name = basename(Path::new(clean.trim()));
    if matches!(name, "" | "." | "..") || name.contains(['\\', '/', ':']) {
        "(unknown file)".to_owned()
    } else {
        cut(name, 120)
    }
}
fn windows(env: &Value) -> String {
    let number = |v: &Value| v.as_u64().filter(|n| *n <= 9_007_199_254_740_991);
    match number(&env["build"]).filter(|n| *n > 0) {
        Some(build) => {
            if let Some(ubr) = number(&env["ubr"]) {
                format!("{build}.{ubr}")
            } else {
                build.to_string()
            }
        }
        None => "unknown".to_owned(),
    }
}
fn adapters(env: &Value) -> Result<Value> {
    static UNSAFE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)[\\/]|\b(?:VEN|DEV|SUBSYS)_[a-f0-9]{4}|\.(?:exe|dll)\b").unwrap()
    });
    static DRIVER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]+(?:\.[0-9]+){1,3}$").unwrap());
    let mut rows = vec![];
    let list = &env["adapters"];
    if list.is_array() && items(list).is_empty() && env["adapterStatus"] != "unknown" {
        return Ok(json!("none detected"));
    }
    for item in items(list).iter().take(16) {
        ensure!(
            item.is_object(),
            "Invalid adapter entry in environment snapshot"
        );
        ensure!(
            item["name"].is_null() || item["name"].is_string(),
            "Invalid adapter name in environment snapshot"
        );
        let name = line(text(&item["name"]), 100);
        if name.is_empty() || UNSAFE.is_match(&name) {
            continue;
        }
        let kind = one_of(&item["kind"], KINDS);
        let driver = tested(text(&item["driver"]).trim(), &DRIVER, "");
        rows.push(if driver.is_empty() {
            format!("{name} ({kind})")
        } else {
            format!("{name} ({kind}, driver {driver})")
        });
    }
    if rows.is_empty() {
        Ok(json!("unknown"))
    } else {
        Ok(json!(rows))
    }
}
pub fn environment_facts(env: &Value, options: &Value) -> Result<Value> {
    static WDDM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]+(?:\.[0-9]+)+$").unwrap());
    static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:registry(?::HwSchMode)?|dxgi|unavailable)$").unwrap()
    });
    ensure!(
        env.is_null() || env.is_object(),
        "Invalid environment snapshot"
    );
    ensure!(
        options.is_null() || options.is_object(),
        "Invalid environment fact options"
    );
    ensure!(
        options.get("issues").is_none_or(Value::is_array),
        "Invalid deployment issues list"
    );
    ensure!(
        env["hags"].is_null() || env["hags"].is_object(),
        "Invalid HAGS field in environment snapshot"
    );
    ensure!(
        env["vcRuntime"].is_null() || env["vcRuntime"].is_object(),
        "Invalid vcRuntime field in environment snapshot"
    );
    ensure!(
        env["adapters"].is_null() || env["adapters"].is_array(),
        "Invalid adapters field in environment snapshot"
    );
    let hags = &env["hags"];
    let hybrid = match env["hybridGraphics"].as_bool() {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    };
    let mut facts = json!({
        "windowsBuild":windows(env),
        "wddm":tested(text(&env["wddm"]).trim(),&WDDM,"unknown"),
        "hagsPreference":one_of(&hags["preference"],STATES),
        "hagsEffective":one_of(&hags["effective"],STATES),
        "hagsSource":tested(&line(text(&hags["source"]),48),&SOURCE,"unknown"),
        "displayAdapters":adapters(env)?,"hybridGraphics":hybrid,
        "vcRuntimeX64":one_of(&env["vcRuntime"]["x64"],RUNTIMES),
        "vcRuntimeX86":one_of(&env["vcRuntime"]["x86"],RUNTIMES)
    });
    let outcome = &options["outcome"];
    if !outcome.is_null() && outcome != "" {
        ensure!(outcome.is_string(), "Invalid deployment outcome");
        facts["deploymentOutcome"] = json!(one_of(outcome, OUTCOMES));
    }
    let mut issues = vec![];
    for item in items(&options["issues"]).iter().take(32) {
        ensure!(item.is_object(), "Invalid deployment issue entry");
        let rel = &item["rel"];
        ensure!(
            rel.is_null() || rel.is_string(),
            "Invalid deployment issue path"
        );
        let kind = one_of(&item["kind"], ISSUES);
        let phase = one_of(&item["phase"], PHASES);
        let name = if rel == "." && kind == "notWritable" {
            "(game folder)".into()
        } else {
            safe_basename(rel)
        };
        issues.push(format!("{name} ({kind}, {phase})"));
    }
    if !issues.is_empty() {
        facts["deploymentIssues"] = json!(issues);
    }
    Ok(facts)
}

fn model(raw: &Value) -> String {
    static PRODUCT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)(?-u:\b)(?:(?:RTX|GTX)\s*(?:PRO\s*)?A?[0-9]{3,4}(?:\s*Ti)?(?:\s*SUPER)?|RX\s*[0-9]{3,4}(?:\s*(?:XTX|XT|GRE|M))?|ARC(?:\(TM\))?\s*[AB][0-9]{3}|(?:UHD|Iris Xe)\s*(?:Graphics)?\s*[0-9]{0,4})(?-u:\b)").unwrap()
    });
    static VENDOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?-u:\b)(?:NVIDIA|AMD|Intel|Radeon)(?-u:\b)").unwrap());
    let source = text(raw);
    PRODUCT
        .find(source)
        .or_else(|| VENDOR.find(source))
        .map_or_else(|| "unknown".into(), |m| line(m.as_str(), 100))
}
pub fn summary(input: &Value, now: &str) -> Result<String> {
    static SAFE_VERSION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-(?:alpha|beta|preview|rc)(?:\.[0-9]+)?)?$").unwrap()
    });
    static DRIVER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[0-9]{1,6}(?:\.[0-9]{1,6}){1,3}$").unwrap());
    let snapshot = &input["snapshot"];
    let failure = &input["failure"];
    let manifest = &input["manifest"];
    let env = environment_facts(snapshot, &Value::Null)?;
    let route = [&failure["route"], &manifest["route"]]
        .into_iter()
        .map(text)
        .find(|v| ROUTES.contains(v) || COMPONENT_ROUTES.contains(v))
        .unwrap_or("unknown");
    let api = [
        &failure["api"],
        &manifest["game"]["apiLabel"],
        &manifest["game"]["api"],
    ]
    .into_iter()
    .map(text)
    .find(|v| APIS.contains(v))
    .unwrap_or("unknown");
    let mut adapters = vec![];
    for item in items(&snapshot["adapters"]).iter().take(8) {
        let driver = text(&item["driver"]);
        let driver = if DRIVER.is_match(driver) {
            format!(", driver {driver}")
        } else {
            String::new()
        };
        adapters.push(format!(
            "{} ({}{driver})",
            model(&item["name"]),
            one_of(&item["kind"], KINDS)
        ));
    }
    let mut output = format!("NeuralFrame diagnostics (summary)\ngenerated: {now}\n");
    for (label, version) in [("app", &input["version"]), ("electron", &input["electron"])] {
        writeln!(
            output,
            "{label}: {}",
            tested(text(version), &SAFE_VERSION, "unknown")
        )?;
    }
    writeln!(
        output,
        "platform: {}",
        one_of(&input["platform"], &["win32", "linux", "darwin"])
    )?;
    writeln!(output, "route: {route}\napi: {api}")?;
    writeln!(
        output,
        "displayAdapters: {}",
        if adapters.is_empty() {
            "unknown".to_owned()
        } else {
            adapters.join(", ")
        }
    )?;
    for field in [
        "windowsBuild",
        "wddm",
        "hagsPreference",
        "hagsEffective",
        "hybridGraphics",
        "vcRuntimeX64",
        "vcRuntimeX86",
    ] {
        writeln!(output, "{field}: {}", text(&env[field]))?;
    }
    let recovery = input["recoveryPending"]
        .as_bool()
        .map_or_else(|| "unknown".into(), |b| b.to_string());
    writeln!(output, "recoveryPending: {recovery}")?;
    if failure.is_object() {
        writeln!(output, "error: {}", one_of(&failure["code"], CODES))?;
        let phase = one_of(&failure["phase"], PHASES);
        if phase != "unknown" {
            writeln!(output, "phase: {phase}")?;
        }
        writeln!(
            output,
            "deploymentOutcome: {}",
            one_of(&failure["outcome"], OUTCOMES)
        )?;
        let mut counts = Vec::<(String, usize)>::new();
        for issue in items(&failure["issues"]) {
            let kind = one_of(&issue["kind"], ISSUES);
            let phase = one_of(&issue["phase"], PHASES);
            if phase == "unknown" || kind == "unknown" {
                continue;
            }
            let label = format!("{phase} / {kind}");
            if let Some((_, n)) = counts.iter_mut().find(|(name, _)| name == &label) {
                *n += 1;
            } else {
                counts.push((label, 1));
            }
        }
        for (name, count) in counts {
            writeln!(output, "{name}: {count}")?;
        }
    }
    Ok(output)
}
