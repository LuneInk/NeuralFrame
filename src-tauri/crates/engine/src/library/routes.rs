//! Renderer and hardware-independent route policy. Keep the order used by
//! the React route picker, including routes which require explicit opt-in.
use serde_json::{Value, json};
use std::path::Path;
mod gpu;
pub use gpu::{afmf_driver_mode, anr_gpu_reason, gpu_reason, scene_feed_gpu_plan};
mod native;
mod reasons;
pub use native::*;
pub use reasons::*;

pub fn encore_reason(target: &Value) -> Option<&'static str> {
    if target["launcherProtected"] == true {
        return Some("鸣潮继续使用独立加载路线，不切换 Encore。");
    }
    if target["antiCheatWarning"] == true {
        return Some("Encore 不支持带反作弊保护的游戏。");
    }
    if target["bitness"] != 64
        || !(target["api"] == "vulkan"
            || target["api"] == "dxgi"
                && matches!(
                    target["apiLabel"].as_str(),
                    Some("DirectX 11" | "DirectX 12")
                ))
    {
        return Some("Encore 首批支持 64 位 DirectX 11、DirectX 12 和 Vulkan 游戏。");
    }
    match target["hasNativeFg"].as_bool() {
        Some(false) => None,
        Some(true) => Some("已检测到原生帧生成文件；Encore 首批仅适配没有原生补帧的游戏。"),
        _ => Some("帧生成文件检查尚未完成。"),
    }
}

pub fn vulkan_switch_issue(installed_api: &str, target: &Value) -> Option<&'static str> {
    let api = target["api"].as_str().unwrap_or_default();
    (!installed_api.is_empty()
        && !api.is_empty()
        && target["launcherProtected"] != true
        && installed_api != api
        && (api == "vulkan" || installed_api == "vulkan"))
        .then_some("请先在更多操作中卸载并恢复原始文件，再切换 Vulkan 渲染 API。")
}

fn any(target: &Value, keys: &[&str]) -> bool {
    keys.iter().any(|name| target[*name] == true)
}
fn configured(t: &Value) -> bool {
    t["hasOptiScalerConfig"] == true || t["optiFgHost"] == true || t["xeMfgOptiHost"].is_string()
}
pub fn supports_mfg(t: &Value) -> bool {
    t["bitness"] == 64
        && (t["api"] == "vulkan" || (t["api"] == "dxgi" && t["apiLabel"] == "DirectX 12"))
}

pub fn supports_monitor(t: &Value) -> bool {
    t["launcherProtected"] != true
        && matches!(t["bitness"].as_u64(), Some(32 | 64))
        && (matches!(
            t["api"].as_str(),
            Some("dxgi" | "d3d10" | "d3d9" | "vulkan" | "opengl")
        ) || (t["bitness"] == 32 && matches!(t["api"].as_str(), Some("ddraw" | "d3d8"))))
}

pub fn routes_for(t: &Value) -> Vec<&'static str> {
    if t["launcherProtected"] == true || !matches!(t["bitness"].as_u64(), Some(32 | 64)) {
        return vec![];
    }
    let x64 = t["bitness"] == 64;
    let label = &t["apiLabel"];
    let api = t["api"].as_str().unwrap_or_default();
    if api == "d3d10" || (api == "dxgi" && label == "DirectX 10") {
        return vec!["feeder"];
    }
    if matches!(api, "d3d8" | "ddraw") {
        return if x64 { vec![] } else { vec!["feeder"] };
    }
    if !matches!(api, "d3d9" | "opengl" | "vulkan" | "dxgi") {
        return vec![];
    }
    let native = api == "dxgi"
        && x64
        && t["emulator"].is_null()
        && label == "DirectX 12"
        && t["hasNativeDlss"] != false;
    let mut routes = if native {
        vec!["native", "feeder"]
    } else {
        vec!["feeder"]
    };
    if opti_reason(t).is_none() {
        routes.push("optiscaler");
    }
    if x64 && matches!(api, "dxgi" | "d3d9") {
        routes.push("renodx");
    }
    if encore_reason(t).is_none() {
        routes.push("encore");
    }
    routes
}

pub fn component_routes_for(t: &Value) -> Vec<&'static str> {
    if t["launcherProtected"] == true || t["bitness"] != 64 || !t["emulator"].is_null() {
        return vec![];
    }
    let dx12 = t["api"] == "dxgi" && t["apiLabel"] == "DirectX 12";
    let vulkan = t["api"] == "vulkan";
    let mut routes = vec![];
    if dx12 || vulkan {
        for route in ["xemfg", "xemfg-optiscaler", "optifg"] {
            if graphics_route_reason(route, t).is_none() {
                routes.push(route);
            }
        }
        let fg = t["hasNativeDlssFg"] == true;
        if fg {
            routes.push("anr");
            if t["hasAnrAddonHost"] == true {
                routes.push("anr-addon");
            }
            if dx12 {
                routes.push("sm86");
            }
        }
        let path = t["path"]
            .as_str()
            .or_else(|| t["rel"].as_str())
            .unwrap_or_default();
        if (dx12 && fg && t["steamMiles"] == true)
            || Path::new(&path.to_ascii_lowercase())
                .ends_with(r"binaries\win64\deltaforceclient-win64-shipping.exe")
        {
            routes.push("sm86-delta");
        }
    }
    if scene_feed_reason(t).is_none() {
        routes.push("mfg-scene-feed");
    }
    routes
}

pub fn setup_routes(target: &Value) -> Vec<&'static str> {
    if target["launcherProtected"] == true {
        return vec!["wuwa-proxy"];
    }
    let mut routes = routes_for(target);
    routes.extend(component_routes_for(target));
    routes
}

pub fn recommendation(scan: &Value, target: &Value) -> Value {
    if target["launcherProtected"] == true {
        return json!({"route":"wuwa-proxy","reason":null});
    }
    let routes = routes_for(target);
    let install = &scan["install"];
    let normalized = |s: &Value| {
        s.as_str()
            .unwrap_or_default()
            .replace('\\', "/")
            .to_lowercase()
    };
    let exe = normalized(&install["exe"]);
    let keep =
        (exe.is_empty() || exe == normalized(&target["rel"])) && install["route"] == "feeder";
    let native = target["hasNativeDlss"]
        .as_bool()
        .unwrap_or_else(|| native_dlss_present(scan));
    let wanted = if keep || !native { "feeder" } else { "native" };
    let selected = if routes.contains(&wanted) {
        Some(wanted)
    } else {
        routes.first().copied()
    };
    let reason = match selected {
        Some("native") => Some("已检测到原生 DLSS 超分，且该程序使用 64 位 DirectX 12。"),
        Some("feeder") if keep && !exe.is_empty() => {
            Some("该程序已部署 Feeder，沿用现有安装路线。")
        }
        Some("feeder") if !native => Some("未检测到原生 DLSS 超分，Feeder 可提供画面输入。"),
        Some("feeder") => Some("Feeder 可为此程序的渲染 API 提供画面输入。"),
        Some(_) => Some("此方案可用于当前程序和渲染 API。"),
        None => None,
    };
    json!({"route":selected,"reason":reason})
}

pub fn preferred_route<'a>(routes: &[&'a str], preferred: &str) -> &'a str {
    let selectable = |route: &&'a str| *route != "mfg-scene-feed";
    if let Some(route) = routes
        .iter()
        .copied()
        .filter(selectable)
        .find(|r| *r == preferred)
    {
        return route;
    }
    ["xemfg-optiscaler", "optifg", "xemfg", "anr"]
        .into_iter()
        .find(|r| routes.contains(r))
        .or_else(|| routes.iter().copied().find(selectable))
        .unwrap_or_default()
}
