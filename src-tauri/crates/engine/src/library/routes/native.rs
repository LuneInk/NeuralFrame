//! Older manifests and direct API calls may omit per-candidate capabilities.
//! Infer them only from files matching the chosen target's bitness that were
//! not added by NeuralFrame, keeping equivalent full and partial scans.
use super::Value;
use crate::library::inspection::targets::{fsr_fg, upscaler};
use std::collections::HashSet;

fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn native_file<'a>(
    scan: &Value,
    files: impl Iterator<Item = &'a Value>,
    accept: impl Fn(&str, &Value) -> bool,
) -> bool {
    let normalized = |rel: &str| rel.replace('\\', "/").to_lowercase();
    let added: HashSet<_> = rows(&scan["install"]["added"])
        .iter()
        .filter_map(Value::as_str)
        .map(normalized)
        .collect();
    let wanted = &scan["chosen"]["bitness"];
    files
        .filter(|file| {
            file.is_object()
                && file["featureMismatch"] != true
                && file
                    .get("bitness")
                    .is_none_or(|bits| !bits.is_null() && (wanted.is_null() || bits == wanted))
                && !added.contains(&normalized(file["rel"].as_str().unwrap_or_default()))
        })
        .any(|file| {
            let name = ["name", "rel", "path"]
                .iter()
                .find_map(|k| file[*k].as_str().filter(|v| !v.is_empty()))
                .unwrap_or_default()
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            accept(&name, file)
        })
}

pub fn native_dlss_present(scan: &Value) -> bool {
    native_file(
        scan,
        std::iter::once(&scan["primaryDlss"]).chain(rows(&scan["dlssFiles"])),
        |name, file| {
            name == "nvngx_dlss.dll"
                && !file["version"]
                    .as_str()
                    .unwrap_or_default()
                    .trim()
                    .starts_with("1.")
        },
    )
}

pub fn native_upscaler_present(scan: &Value) -> bool {
    native_file(scan, rows(&scan["upscalerFiles"]).iter(), |name, _| {
        upscaler(name)
    })
}

pub fn native_xemfg_dx12_upscaler_present(scan: &Value) -> bool {
    native_file(scan, rows(&scan["upscalerFiles"]).iter(), |_, file| {
        file["xeMfgDx12Input"] == true
    })
}

pub fn native_xemfg_vk_upscaler_present(scan: &Value) -> bool {
    native_file(scan, rows(&scan["upscalerFiles"]).iter(), |_, file| {
        file["xeMfgVkInput"] == true
    })
}

pub fn native_fg_kind(scan: &Value, kind: &str) -> bool {
    let files = rows(&scan["dlssFiles"])
        .iter()
        .chain(rows(&scan["streamlineFiles"]))
        .chain(rows(&scan["upscalerFiles"]));
    native_file(scan, files, |name, _| {
        let found = match name {
            "nvngx_dlssg.dll" | "sl.dlss_g.dll" => "dlss",
            "libxess_fg.dll" => "xess",
            "ffx_fsr3_x64.dll" | "amd_fidelityfx_dx12.dll" | "amd_fidelityfx_vk.dll" => {
                "fsr-combined"
            }
            name if fsr_fg(name) => "fsr",
            _ => return false,
        };
        kind.is_empty() || kind == found
    })
}

pub fn native_fg_present(scan: &Value) -> bool {
    native_fg_kind(scan, "")
}

pub fn native_dlss_fg_present(scan: &Value) -> bool {
    native_fg_kind(scan, "dlss")
}
