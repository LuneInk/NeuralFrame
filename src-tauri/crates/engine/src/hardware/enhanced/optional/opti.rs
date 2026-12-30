use super::*;
use crate::library::inspection::hosts::Config;
pub(super) const FIELDS: [(&str, &str, &str); 3] = [
    ("Plugins", "LoadAsiPlugins", "true"),
    ("FrameGen", "FGInput", "Upscaler"),
    ("FrameGen", "FGOutput", "XeFG"),
];

pub(super) fn xemfg(root: &Path, exe: &Path, manifest: &Value, profile: Option<&Path>) -> Value {
    let bin = exe.parent().unwrap_or(root);
    let host = hosts::xemfg_host(exe).unwrap_or_default();
    let receipt = &manifest["graphicsRoute"];
    let mut state =
        json!({"route":"xemfg-optiscaler","exePath":exe,"filesPresent":false,"enabled":null});
    copy_keys(&mut state, &host, &["hostVersion"]);
    copy_keys(&mut state, receipt, &["mfgPackageId"]);
    let _ = (|| -> Result<()> {
        let plugin = checked(bin, PLUGIN)?;
        let hash = if string(&receipt["providerSha256"]).is_empty() {
            &receipt["files"][relative(root, &plugin)]
        } else {
            &receipt["providerSha256"]
        };
        let saved = by_version(&receipt["providerVersion"], hash, profile);
        let present = (string(&receipt["mfgPackageId"]).is_empty() || saved.is_object())
            && matches(
                &plugin,
                if saved.is_object() {
                    &saved
                } else {
                    &pack(MOD)["files"][0]
                },
            );
        if present {
            state["providerVersion"] = if saved.is_object() {
                &saved["version"]
            } else {
                &pack(MOD)["version"]
            }
            .clone();
        }
        state["upgradeHost"] = receipt["hostUpgrade"].is_object().into();
        let config = Config::load(&checked(bin, "OptiScaler.ini")?)
            .filter(|cfg| cfg.unambiguous(&HOSTS["xemfg"]["keys"]));
        state["filesPresent"] = (host["support"].is_string()
            && (manifest["game"]["api"] != "vulkan" || host["support"] == "dx12-vulkan")
            && present
            && matches(&checked(bin, LICENSE)?, &pack(NOTICE)["files"][0]))
        .into();
        if let Some(cfg) = config {
            state["enabled"] = cfg
                .get("FrameGen", "Enabled")
                .is_some_and(|s| s.eq_ignore_ascii_case("true"))
                .into();
            if !FIELDS.iter().all(|(section, key, value)| {
                cfg.get(section, key)
                    .is_some_and(|s| s.eq_ignore_ascii_case(value))
            }) {
                state["error"] = "OptiScaler 的插件加载、帧生成输入或输出已变化。".into();
            }
        }
        Ok(())
    })();
    state
}

pub(super) fn flag(config: &Config, section: &str, key: &str, fallback: bool) -> Result<bool> {
    match config
        .get(section, key)
        .unwrap_or("auto")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "auto" | "0" | "1" => Ok(fallback),
        "true" => Ok(true),
        "false" => Ok(false),
        _ => anyhow::bail!("OptiScaler.ini 中的 {section}.{key} 不是有效的开关。"),
    }
}

pub(super) fn input_settings(
    config: &Config,
    available: &Value,
) -> Result<Vec<(&'static str, &'static str, &'static str)>> {
    let inputs = &HOSTS["optifg"]["inputs"];
    let mut candidates = vec![];
    for kind in items(available).iter().filter_map(Value::as_str) {
        let Some(keys) = inputs.get(kind).and_then(Value::as_array) else {
            continue;
        };
        let mut changes = vec![];
        for key in keys.iter().filter_map(Value::as_str) {
            if !flag(config, "Inputs", key, true)? {
                changes.push(("Inputs", key, "true"));
            }
        }
        if kind == "fsr2" {
            for key in ["UseFsr2Dx11Inputs", "UseFsr2VulkanInputs"] {
                if flag(config, "Inputs", key, false)? {
                    changes.push(("Inputs", key, "false"));
                }
            }
        }
        candidates.push(changes);
    }
    candidates
        .into_iter()
        .min_by_key(Vec::len)
        .ok_or_else(|| anyhow::anyhow!("OptiFG 尚未识别到当前程序可读取的超分输入。"))
}

pub(super) fn optifg(exe: &Path, manifest: &Value) -> Value {
    let mut state = json!({"route":"optifg","exePath":exe,"filesPresent":false,"engine":"FSR FG","enabled":null,"neural":false});
    let Some(version) = hosts::optifg_host(exe) else {
        return state;
    };
    let Some(config) = exe
        .parent()
        .and_then(|d| Config::load(&d.join("OptiScaler.ini")))
    else {
        return state;
    };
    state["providerVersion"] = version.into();
    state["filesPresent"] = true.into();
    let result = (|| -> Result<()> {
        state["enabled"] = flag(&config, "FrameGen", "Enabled", false)?.into();
        let field = |section: &str, key: &str| {
            config
                .get(section, key)
                .unwrap_or("auto")
                .to_ascii_lowercase()
        };
        ensure!(
            field("FrameGen", "FGInput") == "upscaler"
                && field("FrameGen", "FGOutput") == "fsrfg"
                && !flag(&config, "DlssNr", "Enabled", false)?
                && matches!(
                    field("Upscalers", "Dx12Upscaler").as_str(),
                    "ffx" | "fsr21" | "fsr22" | "xess"
                ),
            "OptiFG 的输入、输出或神经渲染设置已变化，请核对游戏内配置。"
        );
        ensure!(
            input_settings(&config, &manifest["graphicsRoute"]["inputs"])?.is_empty(),
            "OptiScaler 已关闭此游戏所需的超分输入。"
        );
        Ok(())
    })();
    if let Err(e) = result {
        state["error"] = e.to_string().into();
    }
    state
}
