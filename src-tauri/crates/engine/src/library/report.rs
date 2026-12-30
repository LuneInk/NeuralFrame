//! Version 1 read-only compatibility reports. Streamed and exported rows
//! pass through the same normalizer. Only relative executable names survive.
use super::{api_preference, compatibility, details, inspection, routes, steam};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{fmt::Write, path::Path};

mod batch;
pub use batch::Batch;

pub const SCHEMA: &str = "neuralframe-compatibility-report";
pub const LIMIT: usize = 500;
const SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn truncate(value: &str, max: usize) -> &str {
    let mut units = 0;
    for (at, ch) in value.char_indices() {
        units += ch.len_utf16();
        if units > max {
            return &value[..at];
        }
    }
    value
}

fn relative(exe: &str) -> &str {
    if exe.starts_with(['\\', '/'])
        || (exe.as_bytes().get(1) == Some(&b':') && exe.as_bytes()[0].is_ascii_alphabetic())
        || exe.split(['\\', '/']).any(|part| part == "..")
        || exe.bytes().any(|b| b < 32)
    {
        ""
    } else {
        truncate(exe, 500)
    }
}

fn valid_route(route: &&str) -> bool {
    !route.is_empty()
        && route
            .bytes()
            .all(|c| c == b'-' || c.is_ascii_digit() || c.is_ascii_lowercase())
}

pub fn row(value: &Value) -> Result<Value> {
    let name = text(&value["name"]).trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    ensure!(!name.is_empty(), "扫描结果缺少游戏名称");
    let routes = items(&value["routes"])
        .iter()
        .filter_map(Value::as_str)
        .filter(valid_route)
        .take(32)
        .collect::<Vec<_>>();
    let preferred = text(&value["recommendedRoute"]);
    let recommended = if routes.contains(&preferred)
        && routes::preferred_route(&routes, preferred) == preferred
    {
        preferred
    } else {
        ""
    };
    let status = match text(&value["status"]) {
        s @ ("supported" | "verify" | "unsupported" | "error") => s,
        _ => "verify",
    };
    let hint = value["driverHint"]
        .as_str()
        .filter(|v| matches!(*v, "afmf" | "afmf-fullscreen"));
    let bits = value["bitness"].as_u64().filter(|v| matches!(v, 32 | 64));
    let count = value["candidateCount"]
        .as_u64()
        .filter(|v| *v <= SAFE_INTEGER)
        .unwrap_or_default();
    Ok(json!({
        "name":truncate(name,160),"exe":relative(text(&value["exe"])),"candidateCount":count,
        "status":status,"api":truncate(text(&value["api"]),80),"bitness":bits,
        "nativeDlss":value["nativeDlss"]==true,"nativeFg":value["nativeFg"]==true,"nativeDlssFg":value["nativeDlssFg"]==true,
        "antiCheat":value["antiCheat"]==true,"routes":routes,"recommendedRoute":recommended,"driverHint":hint,
        "message":truncate(text(&value["message"]),500)
    }))
}

fn create(
    rows: &[Value],
    at: &str,
    complete: bool,
    total: u64,
    status: Option<&str>,
) -> Result<Value> {
    ensure!(rows.len() <= LIMIT, "批量扫描最多支持 500 个游戏");
    ensure!(total <= SAFE_INTEGER, "扫描报告总数无效");
    let mut report = json!({"schema":SCHEMA,"version":1,"generatedAt":at,"readOnly":true,"complete":complete,"total":total});
    if let Some(status) = status {
        ensure!(
            !complete && matches!(status, "stopped" | "error"),
            "扫描报告完整性标记无效"
        );
        report["scanStatus"] = json!(status);
    }
    report["rows"] = Value::Array(rows.iter().map(row).collect::<Result<_>>()?);
    Ok(report)
}

pub fn parse(value: &Value) -> Result<Value> {
    ensure!(
        value["schema"] == SCHEMA
            && value["version"] == 1
            && value["readOnly"] == true
            && value["generatedAt"].is_string(),
        "扫描报告格式不受支持"
    );
    let rows = value["rows"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("批量扫描最多支持 500 个游戏"))?;
    ensure!(rows.len() <= LIMIT, "批量扫描最多支持 500 个游戏");
    let complete = value
        .get("complete")
        .unwrap_or(&Value::Bool(true))
        .as_bool()
        .ok_or_else(|| anyhow::anyhow!("扫描报告完整性标记无效"))?;
    let total = if let Some(value) = value.get("total") {
        value
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("扫描报告总数无效"))?
    } else {
        rows.len() as u64
    };
    create(
        rows,
        text(&value["generatedAt"]),
        complete,
        total,
        value.get("scanStatus").map(text),
    )
}

fn cell(value: &str) -> String {
    let trimmed = value.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}');
    let prefix =
        if trimmed.starts_with(['=', '+', '-', '@']) || value.starts_with(['\t', '\r', '\n']) {
            "'"
        } else {
            ""
        };
    format!("\"{prefix}{}\"", value.replace('"', "\"\""))
}

pub fn csv(report: &Value) -> String {
    const COLUMNS: [&str; 14] = [
        "name",
        "exe",
        "candidateCount",
        "status",
        "api",
        "bitness",
        "nativeDlss",
        "nativeFg",
        "nativeDlssFg",
        "antiCheat",
        "recommendedRoute",
        "routes",
        "driverHint",
        "message",
    ];
    let rows = items(&report["rows"]);
    let partial = report["complete"] == false;
    let mut header = COLUMNS.to_vec();
    let mut metadata = Vec::new();
    if partial {
        header.extend(["scanStatus", "completed", "plannedTotal"]);
        metadata.push(cell(report["scanStatus"].as_str().unwrap_or("stopped")));
        metadata.push(cell(&rows.len().to_string()));
        metadata.push(cell(&report["total"].to_string()));
    }
    let mut result = format!(
        "\u{feff}{}\r\n",
        header.into_iter().map(cell).collect::<Vec<_>>().join(",")
    );
    for i in 0..rows.len().max(usize::from(partial)) {
        let row = rows.get(i).unwrap_or(&Value::Null);
        let mut values = COLUMNS
            .map(|field| match &row[field] {
                Value::String(s) => cell(s),
                Value::Null => cell(""),
                Value::Array(routes) => {
                    cell(&routes.iter().map(text).collect::<Vec<_>>().join("|"))
                }
                other => cell(&other.to_string()),
            })
            .to_vec();
        values.extend_from_slice(&metadata);
        let _ = write!(result, "{}\r\n", values.join(","));
    }
    result
}

fn available(route: &str, target: &Value, gpu: &Value) -> bool {
    if routes::gpu_reason(route, gpu).is_some() {
        return false;
    }
    if route == "encore" || route.starts_with("sm86") {
        // These engines require a confirmed card model even when the system
        // inventory failed. Perform the same additional check as installation.
        if gpu.is_null() {
            return false;
        }
        if route == "sm86-delta" {
            let mut fresh = target.clone();
            fresh["steamMiles"] = json!(steam::miles(Path::new(text(&target["path"]))));
            return routes::component_routes_for(&fresh).contains(&route);
        }
    }
    true
}

fn supported(target: &Value, gpu: &Value) -> Vec<&'static str> {
    if target["launcherProtected"] == true {
        let client = Path::new(&text(&target["path"]).to_ascii_lowercase())
            .ends_with(r"client\binaries\win64\client-win64-shipping.exe");
        return if client
            && target["bitness"] == 64
            && matches!(text(&target["api"]), "dxgi" | "vulkan")
            && !matches!(text(&target["apiLabel"]), "DirectX 10" | "DirectX 11")
            && gpu["nvidiaPresent"] != false
        {
            vec!["wuwa-proxy"]
        } else {
            vec![]
        };
    }
    routes::setup_routes(target)
        .into_iter()
        .filter(|route| available(route, target, gpu))
        .collect()
}

pub fn assess(
    name: &str,
    scan: &Value,
    target: &Value,
    hardware: &Value,
    anti_cheat: bool,
    managed: bool,
) -> Result<Value> {
    let count = items(&scan["exeCandidates"]).len();
    let mut out = json!({"name":name,"candidateCount":count,"antiCheat":anti_cheat,
        "exe":target["rel"],"api":target["apiLabel"],"bitness":target["bitness"],"nativeDlss":target["hasNativeDlss"],
        "nativeFg":target["hasNativeFg"],"nativeDlssFg":target["hasNativeDlssFg"]});
    let early = if target.is_null() {
        Some((
            "unsupported",
            match text(&scan["emptyReason"]) {
                "xbox-protected" => "此 Xbox 游戏未暴露可读取的主程序。",
                "installer" => "此目录是安装包，请选择已安装游戏的目录。",
                "no-exe" => "没有可执行文件",
                "renderer-in-dll" => "渲染器位于 DLL",
                _ => "未识别图形程序",
            },
        ))
    } else if managed {
        Some(("unsupported", "此目录由模组管理器管理。"))
    } else {
        routes::vulkan_switch_issue(text(&scan["install"]["api"]), target)
            .map(|reason| ("verify", reason))
    };
    if let Some((status, message)) = early {
        out["status"] = json!(status);
        out["message"] = json!(message);
        return row(&out);
    }
    let gpu = &hardware["gpu"];
    let routes = supported(target, gpu);
    let preferred = routes::recommendation(scan, target);
    let selected = routes::preferred_route(&routes, text(&preferred["route"]));
    let manual = !routes.is_empty() && selected.is_empty();
    let ambiguous = text(&target["api"]).is_empty() || target["apiLabel"] == "DirectX 11/12";
    let unknown = gpu["nvidiaPresent"].is_null();
    let review = anti_cheat || ambiguous || unknown || manual || (routes.is_empty() && count > 1);
    let status = if review {
        "verify"
    } else if routes.is_empty() {
        "unsupported"
    } else {
        "supported"
    };
    let message = if anti_cheat {
        "检测到反作弊保护，请在游戏详情中确认。"
    } else if ambiguous {
        "请在游戏详情中确认实际使用的图形 API。"
    } else if unknown {
        "显卡识别尚未完成，请在游戏详情中确认。"
    } else if routes.is_empty() {
        "当前程序、图形 API 与显卡没有匹配的安装路线。"
    } else if manual {
        "仅有实验性场景输入可选，请在游戏详情中手动选择并核对引擎版本。"
    } else {
        ""
    };
    if selected.is_empty() && routes::routes_for(target).contains(&"feeder") {
        out["driverHint"] = json!(routes::afmf_driver_mode(target, hardware));
    }
    out["status"] = json!(status);
    out["routes"] = json!(routes);
    out["recommendedRoute"] = json!(selected);
    out["message"] = json!(message);
    row(&out)
}

pub fn scan_game(
    root: &Path,
    name: &str,
    profile: &Path,
    state: &Value,
    hardware: &Value,
) -> Result<Value> {
    let scan = inspection::browse_game(root, profile);
    let exe = scan["chosen"]["path"].as_str().map(Path::new);
    let guards = compatibility::anti_cheat_details(root, exe);
    let mut target = Value::Null;
    if let Some(path) = exe {
        target = details::setup_target(
            root,
            &scan,
            &scan["chosen"],
            api_preference(state, root, path),
        );
        target["antiCheatWarning"] = guards["antiCheatWarning"].clone();
    }
    let managed = exe.is_some() && compatibility::target_issue(root, exe).is_some();
    assess(
        name,
        &scan,
        &target,
        hardware,
        guards["antiCheatWarning"] == true,
        managed,
    )
}
