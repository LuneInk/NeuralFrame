//! Neural input and bridge support depends on the verified OptiScaler build
//! and the upscaler exports used by the *selected* executable and API.
use super::*;
use crate::storage::journal::{JournalError, key};
use anyhow::ensure;
use std::collections::HashSet;

fn dx11_inputs(tx: &Transaction, scan: &Value) -> Vec<&'static str> {
    let managed = rows(&scan["install"]["added"])
        .iter()
        .map(|rel| key(Path::new(text(rel))))
        .collect::<HashSet<_>>();
    rows(&scan["dlssFiles"])
        .iter()
        .chain(rows(&scan["upscalerFiles"]))
        .filter_map(|file| {
            if file["bitness"] != 64
                || file["featureMismatch"] == true
                || managed.contains(&key(Path::new(text(&file["rel"]))))
            {
                return None;
            }
            let (kind, names) = match text(&file["name"]).to_ascii_lowercase().as_str() {
                "nvngx_dlss.dll" if !text(&file["version"]).starts_with("1.") => (
                    "dlss",
                    [
                        "NVSDK_NGX_D3D11_CreateFeature",
                        "NVSDK_NGX_D3D11_EvaluateFeature",
                        "NVSDK_NGX_D3D11_ReleaseFeature",
                    ],
                ),
                "libxess_dx11.dll" => (
                    "xess",
                    [
                        "xessD3D11CreateContext",
                        "xessD3D11Init",
                        "xessD3D11Execute",
                    ],
                ),
                _ => return None,
            };
            let path = tx.effective(Path::new(text(&file["path"])))?;
            Pe::open(&path)
                .ok()??
                .has_exports(&names.map(str::to_owned), None)
                .then_some(kind)
        })
        .collect()
}
pub(super) fn supports_output(bridge: &str, output: &str, release: &Value) -> bool {
    match output {
        "ffx_12" | "fsr21_12" | "fsr22_12" => true,
        "xess_12" => bridge == "Dx11Upscaler",
        "dlss_12" => {
            bridge == "Dx11Upscaler"
                || build(text(&release["version"]))
                    .is_some_and(|b| b["capabilities"]["dlss12VulkanBridge"] == true)
        }
        "" | "auto" | "dlss" | "fsr21" | "fsr22" | "ffx" | "xess" => {
            bridge == "VulkanUpscaler" && release["nativeVulkanNr"] == true
        }
        _ => false,
    }
}
fn enabled(config: &Config, kind: &str) -> bool {
    let fields: &[&str] = match kind {
        "dlss" => &["EnableDlssInputs"],
        "xess" => &["EnableXeSSInputs"],
        "ffx" => &["EnableFfxInputs", "UseFfxInputs"],
        "fsr2" => &["EnableFsr2Inputs", "UseFsr2Inputs"],
        "fsr3" => &["EnableFsr3Inputs", "UseFsr3Inputs"],
        _ => return false,
    };
    let is = |field: &str, v: &str| {
        config
            .get("Inputs", field)
            .is_some_and(|s| s.eq_ignore_ascii_case(v))
    };
    fields.iter().all(|field| !is(field, "false"))
        && (kind != "fsr2"
            || (!is("UseFsr2Dx11Inputs", "true") && !is("UseFsr2VulkanInputs", "true")))
}

pub fn assert_neural_target(tx: &Transaction, scan: &Value, manifest: &Value) -> Result<()> {
    let target = &scan["chosen"];
    let exe = Path::new(text(&target["path"]));
    let invalid = || {
        JournalError::Rejected(
            "errOptiPayload",
            "当前游戏程序的 OptiScaler 宿主、配套文件或配置已变化，请重新应用安装方式。".into(),
        )
    };
    ensure!(
        tx.safe(text(&scan["install"]["exe"]))
            .is_ok_and(|file| key(&file) == key(exe)),
        invalid()
    );
    let (config, release) =
        verified_host(exe, text(&target["api"]), &manifest["optiscaler"], Some(tx))
            .ok_or_else(invalid)?;
    let api = match text(&target["api"]) {
        "vulkan" => "vulkan",
        "dxgi" => text(&target["apiLabel"]),
        _ => "",
    };
    let mut types = Vec::new();
    if target["bitness"] == 64 && (target["emulator"].is_null() || target["emulator"] == false) {
        match api {
            "DirectX 12" => types.extend(rows(&target["optiFgInputs"]).iter().map(text)),
            "DirectX 11" => types.extend(dx11_inputs(tx, scan)),
            "vulkan" => {
                types.extend(rows(&target["classicVkUpscalerInputs"]).iter().map(text));
                if target["hasXeMfgDlssSrVk"] == true {
                    types.push("dlss")
                }
            }
            _ => (),
        }
    }
    let bridge = match api {
        "DirectX 11" => Some("Dx11Upscaler"),
        "vulkan" => Some("VulkanUpscaler"),
        _ => None,
    };
    if let Some(field) = bridge {
        let output = config
            .get("Upscalers", field)
            .unwrap_or("auto")
            .to_ascii_lowercase();
        ensure!(
            supports_output(field, &output, release),
            JournalError::Rejected(
                "errOptiPayload",
                "当前 OptiScaler 的超分输出不能在所选渲染接口上运行神经渲染。".into()
            )
        );
    }
    ensure!(
        types.iter().any(|kind| enabled(&config, kind)),
        JournalError::Rejected(
            "errOptiNeedsDlss",
            "当前游戏程序和渲染接口缺少已启用的 OptiScaler 超分输入。".into()
        )
    );
    Ok(())
}
