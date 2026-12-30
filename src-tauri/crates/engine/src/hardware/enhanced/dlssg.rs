use super::{file, items, relative, string};
use crate::{
    hardware::{adapters::has, models::UNLOCKERS},
    library::version::Version,
    pe::Pe,
    scan::find_markers,
    storage,
};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn inspect(path: &Path) -> std::io::Result<Value> {
    let markers = find_markers(
        path,
        &[
            "dlssg_to_fsr3".into(),
            "amd_fidelityfx".into(),
            "nvngx_dlssg.pdb".into(),
            "DLSSGInstanceManager".into(),
        ],
    )?;
    let mut pe = Pe::open(path).ok().flatten();
    let info = pe.as_mut().map(Version::read).unwrap_or_default();
    let version = info.number();
    let sha = storage::sha256(path)?;
    let fake = markers
        .iter()
        .any(|s| matches!(s.as_str(), "dlssg_to_fsr3" | "amd_fidelityfx"))
        || info.mentions("dlssg-to-fsr3")
        || info.mentions("Nukem9");
    let genuine = !fake
        && info.matches_nvidia("fg")
        && pe.as_mut().is_some_and(|pe| {
            pe.bitness(true, false) == Some(64)
                && (!markers.is_empty()
                    || (info.mentions("NVIDIA")
                        && ["D3D12", "VULKAN"].iter().any(|api| {
                            let names = ["CreateFeature", "EvaluateFeature", "ReleaseFeature"]
                                .map(|name| format!("NVSDK_NGX_{api}_{name}"));
                            pe.has_exports(&names, Some("nvngx_dlssg.dll"))
                        })))
        });
    if !genuine {
        let reason = if fake {
            "检测到 nvngx_dlssg.dll 实际为第三方 dlssg-to-fsr3 (AMD FSR3 替换补丁)，并非真正的 NVIDIA DLSS-G 运行时！"
        } else {
            "该 nvngx_dlssg.dll 不是有效的 64 位 NVIDIA NGX DLSS-G 原生运行时"
        };
        return Ok(
            json!({"exists":true,"valid":false,"isFakeWrapper":fake,"filePath":path,"version":version,"sha256":sha,"reason":reason}),
        );
    }
    let version = version.as_deref().unwrap_or("0.0.0.0");
    let known = items(&UNLOCKERS["renodxAddon"]["supportedDlssg"])
        .iter()
        .any(|v| v == version);
    let reason = if known {
        format!("NVIDIA 原生 DLSS-G {version}，支持 x2/x3/x4 多帧生成管线")
    } else {
        "已识别 NVIDIA DLSS-G，此版本的多帧生成配套尚未验证。".to_owned()
    };
    Ok(
        json!({"exists":true,"valid":true,"isFakeWrapper":false,"filePath":path,
        "fileName":path.file_name().unwrap_or_default().to_string_lossy(),"size":fs::metadata(path)?.len(),
        "version":version,"sha256":sha,"supportsMfgX3X4":known,"reason":reason}),
    )
}

pub fn inspect_dlssg_binary(file: &Path) -> Value {
    if file.as_os_str().is_empty() || !file.exists() {
        return json!({"exists":false,"valid":false,"isFakeWrapper":false,"version":null,"reason":"未检测到 nvngx_dlssg.dll"});
    }
    inspect(file).unwrap_or_else(|error| {
        json!({"exists":true,"valid":false,"isFakeWrapper":false,"version":null,
        "reason":format!("读取失败: {error}")})
    })
}

pub(super) fn conflicts(root: &Path, dir: &Path, scan: &Value, primary: &Value) -> Vec<Value> {
    let Ok(files) = fs::read_dir(dir) else {
        return vec![];
    };
    let mut files = files
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    files.sort();
    let mut result = Vec::new();
    let paired = files
        .iter()
        .any(|f| f.eq_ignore_ascii_case("renodx-mfgunlock.addon64"));
    for name in &files {
        if has!(name, r"dlssg_to_fsr3") {
            result.push(json!({"severity":"error","file":name,"code":"CONFLICT_DLSSG_TO_FSR3",
                "message":format!("检测到第三方 FSR3 帧生成替换组件 ({name})，会劫持并阻止原生 NVIDIA DLSS-G 运行。")}));
        }
        if paired && has!(name, r"^(version|winmm|dinput8|winhttp)\.dll$") {
            let path = dir.join(name);
            if Version::open(&path).mentions("MFGUnlocker")
                || find_markers(&path, &["RTXMFG-Universal".into()]).is_ok_and(|v| !v.is_empty())
            {
                result.push(json!({"severity":"warning","file":name,"code":"DUPLICATE_MFG_UNLOCKER",
                    "message":format!("同时存在独立代理版 MFGUnlocker ({name}) 与 ReShade 插件版 renodx-mfgunlock.addon64，双钩子同时拦截 slDLSSGSetOptions 可能导致冲突。")}));
            }
        }
    }
    let mut candidates = Vec::new();
    for item in items(&scan["dlssFiles"]) {
        if item["bitness"] == 64
            && string(&item["name"]).eq_ignore_ascii_case("nvngx_dlssg.dll")
            && let Some(path) = file(&item["path"])
            && !candidates.contains(&path.to_owned())
        {
            candidates.push(path.to_owned());
        }
    }
    if let Some(adjacent) = files
        .iter()
        .find(|f| f.eq_ignore_ascii_case("nvngx_dlssg.dll"))
        .map(|f| dir.join(f))
        && !candidates.contains(&adjacent)
    {
        candidates.push(adjacent);
    }
    for path in candidates {
        let other;
        let check = if file(&primary["filePath"]) == Some(&path) {
            primary
        } else {
            other = inspect_dlssg_binary(&path);
            &other
        };
        if check["isFakeWrapper"] == true {
            result.push(json!({"severity":"error","file":relative(root,&path),"code":"CONFLICT_FAKE_DLSSG","message":check["reason"]}));
        }
    }
    let chosen = &scan["chosen"];
    let api = string(&chosen["apiLabel"]);
    let name = string(&chosen["name"]);
    if !matches!(api, "" | "DirectX 12" | "Vulkan") {
        result.push(json!({"severity":"error","file":name,"code":"UNSUPPORTED_API_FOR_MFG",
            "message":format!("当前游戏图形接口为 {api}，而 NVIDIA 原生 DLSS-G / Streamline 帧生成仅支持 DirectX 12 与 Vulkan。")}));
    }
    if chosen["bitness"]
        .as_u64()
        .is_some_and(|v| v != 0 && v != 64)
    {
        result.push(
            json!({"severity":"error","file":name,"code":"UNSUPPORTED_BITNESS_FOR_MFG",
            "message":"32 位游戏不支持 64 位 NVIDIA NGX DLSS-G 原生多帧生成。"}),
        );
    }
    result
}
