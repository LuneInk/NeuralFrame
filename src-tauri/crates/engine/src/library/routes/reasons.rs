use super::{Value, any, configured, supports_mfg};

pub fn opti_reason(target: &Value) -> Option<&'static str> {
    if target["bitness"] != 64
        || !target["emulator"].is_null()
        || !matches!(target["api"].as_str(), Some("dxgi" | "vulkan"))
        || target["apiLabel"] == "DirectX 10"
    {
        return Some("optiUnsupported");
    }
    (!any(target, &["hasNativeDlss", "hasNativeUpscaler"])).then_some("optiNeedsDlss")
}

fn xemfg_target(target: &Value) -> Option<&'static str> {
    if any(target, &["antiCheatWarning", "launcherProtected"]) {
        return Some("XeMFG 不支持带反作弊保护的游戏。");
    }
    (!target["emulator"].is_null() || !supports_mfg(target))
        .then_some("XeMFG 需要 64 位 DirectX 12 或 Vulkan 游戏。")
}

pub fn xemfg_reason(target: &Value) -> Option<&'static str> {
    if let Some(issue) = xemfg_target(target) {
        return Some(issue);
    }
    if target["xeMfgOptiHost"].is_string() {
        return Some("已识别 OptiScaler 10 宿主，请使用 XeMFG 插件路线。");
    }
    if configured(target) {
        return Some("游戏已有 OptiScaler 配置，与独立 XeMFG 冲突。");
    }
    if target["api"] == "vulkan" {
        return (!any(target, &["hasXeMfgDlssSrVk", "hasXeMfgDlssRrVk"]))
            .then_some("Vulkan 下独立 XeMFG 需要游戏提供 DLSS 超分或光线重建输入。");
    }
    (!any(target,&["hasXeMfgDlssSrDx12","hasXeMfgDlssRrDx12","hasXeMfgDlssFgDx12","hasXeMfgDx12Upscaler"]))
        .then_some("独立 XeMFG 需要游戏提供 DLSS-G、DLSS 超分或光线重建、XeSS 超分或 FSR 3.1 及更新版本的超分输入。")
}

pub fn xemfg_opti_reason(target: &Value) -> Option<&'static str> {
    if let Some(issue) = xemfg_target(target) {
        return Some(issue);
    }
    let vulkan = target["api"] == "vulkan";
    if !target["xeMfgOptiHost"].is_string() || (vulkan && target["xeMfgOptiHost"] != "dx12-vulkan")
    {
        return Some("XeMFG 插件需要与当前图形 API 兼容的 OptiScaler 10 宿主及 Intel 配套运行库。");
    }
    let inputs = if vulkan {
        ["hasXeMfgDlssSrVk", "hasXeMfgVkUpscaler"]
    } else {
        ["hasXeMfgDlssSrDx12", "hasXeMfgDx12Upscaler"]
    };
    (!any(target, &inputs)).then_some("XeMFG 插件的 Upscaler 模式需要游戏提供可用的超分输入。")
}

pub fn opti_fg_reason(target: &Value) -> Option<&'static str> {
    if any(target, &["antiCheatWarning", "launcherProtected"]) {
        return Some("OptiFG 不支持带反作弊保护的游戏。");
    }
    if target["bitness"] != 64
        || !target["emulator"].is_null()
        || target["api"] != "dxgi"
        || target["apiLabel"] != "DirectX 12"
    {
        return Some("OptiFG 需要 64 位 DirectX 12 游戏。");
    }
    if target["optiFgHost"] != true {
        return Some("OptiFG 需要已识别的 OptiScaler 宿主和配套 AMD FSR 帧生成运行库。");
    }
    (target["hasOptiFgDx12Upscaler"] != true).then_some("OptiFG 需要游戏提供宿主能读取的超分输入。")
}

pub fn scene_feed_reason(target: &Value) -> Option<&'static str> {
    if any(target, &["antiCheatWarning", "launcherProtected"]) {
        return Some("MFG 场景输入不支持带反作弊或启动器保护的游戏。");
    }
    if target["bitness"] != 64
        || !target["emulator"].is_null()
        || target["api"] != "dxgi"
        || !matches!(
            target["apiLabel"].as_str(),
            Some("DirectX 11" | "DirectX 12")
        )
    {
        return Some("MFG 场景输入仅支持 64 位 DirectX 11 或 DirectX 12 游戏。");
    }
    let keys = ["hasNativeDlss", "hasNativeDlssFg", "hasGameStreamlineFg"];
    if any(target, &keys) {
        return Some("已检测到原生 DLSS / DLSS-G，不需要场景输入；请使用常规路线。");
    }
    if keys.iter().any(|key| target[*key] != false) {
        return Some("DLSS 文件检查尚未完成，无法启用场景输入。");
    }
    configured(target).then_some("游戏已有 OptiScaler 宿主或配置，与独立场景输入冲突。")
}

pub fn graphics_route_reason(route: &str, target: &Value) -> Option<&'static str> {
    match route {
        "xemfg" => xemfg_reason(target),
        "xemfg-optiscaler" => xemfg_opti_reason(target),
        "optifg" => opti_fg_reason(target),
        "mfg-scene-feed" => scene_feed_reason(target),
        _ => None,
    }
}
