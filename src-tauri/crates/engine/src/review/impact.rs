use super::*;
use regex::Regex;
use std::sync::LazyLock;

pub fn category(file: &str) -> &'static str {
    let lower = file.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or_default();
    if lower.contains("nvngx_dlssnr") {
        "神经模型"
    } else if lower.contains(".addon") || lower.contains(".asi") {
        "插件"
    } else if matches!(ext, "ini" | "cfg" | "json" | "jsonc") {
        "配置"
    } else if matches!(ext, "fx" | "fxh" | "png" | "dds") {
        "着色器 / 资源"
    } else if binary(file) {
        "运行库 / 加载器"
    } else {
        "辅助文件"
    }
}
type Role = (&'static str, &'static str);
static DEFINED: LazyLock<HashMap<String, Role>> = LazyLock::new(|| {
    let mut items = HashMap::new();
    for (id, role, provider) in [
        ("feeder", "input", "Feeder"),
        ("renodx-nr", "plugin", "RenoDX"),
        ("renodx-multipass", "plugin", "RenoDX"),
        ("mfg-renodx", "frame-generation", "RenoDX"),
        ("mfg-universal", "frame-generation", "MFG Unlocker"),
        ("localization", "plugin", "NeuralFrame"),
        ("overlay", "plugin", "NeuralFrame"),
        ("encore", "runtime", "RTX Encore"),
    ] {
        for file in rows(&crate::components::definitions()[id]["files"]) {
            items.insert(text(file).to_lowercase(), (role, provider));
        }
    }
    items.insert("rtxmfg.dll".into(), ("frame-generation", "MFG Unlocker"));
    items
});
static PATTERNS: LazyLock<Vec<(Regex, Role)>> = LazyLock::new(|| {
    [
        (r"nvngx_dlssnr\.dll", "model", "DLSS"),
        (
            r"(nvngx_dlssg|sl\.dlss_g)\.dll",
            "frame-generation",
            "DLSS-G",
        ),
        (r"libxess_fg\.dll", "frame-generation", "XeSS FG"),
        (
            r"(ffx_fsr3frameinterpolation\w*|amd_fidelityfx_framegeneration_(dx12|vk))\.dll",
            "frame-generation",
            "FSR FG",
        ),
        (r"lumenite_kernel\.fx", "motion", "LumeniteFX"),
        (r"vort_motion\.fx", "motion", "vort_Motion"),
        (r"nvngx_dlssd?\.dll", "runtime", "DLSS"),
        (r"sl\.[a-z0-9_]+\.dll", "runtime", "Streamline"),
        (r"libxess(_dx11)?\.dll", "runtime", "XeSS"),
        (
            r"(ffx_fsr2\w*|ffx_fsr3upscaler\w*|amd_fidelityfx_(dx12|vk|upscaler\w*))\.dll",
            "runtime",
            "FSR",
        ),
        (r"reshade(32|64)\.dll", "runtime", "ReShade"),
        (r"optiscaler\.(asi|dll)", "runtime", "OptiScaler"),
        (
            r"(dxgi|d3d9|d3d11|d3d12|opengl32|dinput8|winmm|version)\.dll",
            "loader",
            "",
        ),
        (r".*\.(conf|ini|cfg|jsonc?|toml|ya?ml)", "config", ""),
        (r".*\.(fx|fxh|png|dds)", "shader", ""),
        (r".*\.(asi|addon(32|64)?)", "plugin", ""),
    ]
    .into_iter()
    .map(|(p, r, s)| (Regex::new(&format!("^{p}$")).unwrap(), (r, s)))
    .collect()
});
fn role(file: &str, shared: bool) -> Option<Role> {
    let lower = file.to_lowercase();
    if let Some(r) = DEFINED.get(&lower) {
        return Some(*r);
    }
    if shared && lower == "installs.json" {
        return Some(("record", ""));
    }
    if lower
        .strip_prefix("ffx_fsr3frameinterpolation")
        .is_some_and(|s| s.starts_with("swapchain") || s.starts_with("_swapchain"))
    {
        return None;
    }
    PATTERNS
        .iter()
        .find_map(|(p, r)| p.is_match(&lower).then_some(*r))
}

pub fn impact(kind: &str, changes: &[Value], shared: &Path) -> Value {
    let empty = json!({"write":0,"restore":0,"remove":0,"reuse":0,"keep":0});
    let mut counts = json!({"game":empty,"shared":empty});
    let mut entries = vec![];
    let mut unclassified = 0;
    for row in changes {
        let outside = row["scope"] == "shared";
        let changes_file = row["action"] != "keep";
        let action = match text(&row["action"]) {
            "add" | "replace" if matches!(kind, "restore" | "component-rollback") => "restore",
            "add" | "replace" => "write",
            "remove" => "remove",
            _ if row["purpose"] == "reuse" => "reuse",
            _ => "keep",
        };
        let rel = path(&row["rel"]);
        if outside && rel.parent().is_none_or(|f| path_key(f) != path_key(shared)) {
            unclassified += i32::from(changes_file);
            continue;
        }
        let scope = if outside { "shared" } else { "game" };
        counts[scope][action] = json!(counts[scope][action].as_u64().unwrap() + 1);
        if action == "keep" {
            continue;
        }
        let file = if outside {
            row["name"].as_str().unwrap_or(name(rel))
        } else {
            text(&row["rel"])
        };
        let Some((role, provider)) = role(name(Path::new(file)), outside) else {
            unclassified += i32::from(changes_file);
            continue;
        };
        let info = if matches!(action, "write" | "restore") {
            &row["after"]
        } else {
            &row["before"]
        };
        let mut item =
            json!({"role":role,"scope":scope,"action":action,"file":file,"path":row["rel"]});
        if !provider.is_empty() {
            item["provider"] = json!(provider);
        }
        if !text(&info["version"]).is_empty() {
            item["version"] = info["version"].clone();
        }
        entries.push(item);
    }
    let changed = ["write", "restore", "remove"]
        .iter()
        .map(|k| counts["shared"][*k].as_u64().unwrap())
        .sum::<u64>();
    json!({"schema":"neuralframe-preview-impact","version":1,"kind":kind,"entries":entries,"counts":counts,
            "unclassified":unclassified,"sharedChanges":changed})
}
