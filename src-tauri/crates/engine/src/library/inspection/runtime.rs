//! Feature identification uses PE architecture, resource identity and named
//! exports. A conveniently named vendor DLL alone is insufficient evidence.
use super::{Cache, Pe, Version, basename, parent};
use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Dlss,
    Streamline,
    Upscaler,
}

pub fn kind(name: &str) -> Option<Kind> {
    static DLSS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(nvngx_dlss[a-z_]*|nvngx|_nvngx)\.dll$").unwrap());
    static STREAM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^sl\.[a-z_]+\.dll$").unwrap());
    static UPSCALER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(libxess(?:_dx11|_fg)?|amd_fidelityfx_[a-z0-9_]+|ffx_fsr[23][a-z0-9_]*|ffx_(?:backend_dx12|frameinterpolation)_x64)\.dll$"
    ).unwrap()
    });
    if DLSS.is_match(name) {
        Some(Kind::Dlss)
    } else if STREAM.is_match(name) {
        Some(Kind::Streamline)
    } else if UPSCALER.is_match(name) {
        Some(Kind::Upscaler)
    } else {
        None
    }
}

fn nvidia(name: &str) -> Option<&'static str> {
    match name {
        "nvngx_dlss.dll" => Some("sr"),
        "nvngx_dlssg.dll" => Some("fg"),
        "nvngx_dlssd.dll" => Some("rr"),
        "nvngx_dlssnr.dll" => Some("nr"),
        "sl.dlss_g.dll" => Some("sl-fg"),
        _ => None,
    }
}

fn exports(pe: Option<&mut Pe>, symbols: &[&str]) -> bool {
    pe.is_some_and(|pe| {
        pe.has_exports(
            &symbols.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
            None,
        )
    })
}

fn provides(path: &Path, symbols: &[&str]) -> bool {
    exports(Pe::open(path).ok().flatten().as_mut(), symbols)
}

fn ngx(pe: Option<&mut Pe>, api: &str) -> bool {
    let methods = ["CreateFeature", "EvaluateFeature", "ReleaseFeature"]
        .map(|op| format!("NVSDK_NGX_{api}_{op}"));
    pe.is_some_and(|pe| pe.has_exports(&methods, None))
}

#[derive(Debug, Serialize)]
pub struct Runtime {
    pub path: PathBuf,
    pub rel: PathBuf,
    pub name: String,
    pub version: Option<String>,
    pub bitness: Option<u32>,
    pub depth: u8,
    #[serde(flatten)]
    pub evidence: Map<String, Value>,
    #[serde(skip)]
    pub lower: String,
    #[serde(skip)]
    pub kind: Kind,
    #[serde(skip)]
    pub managed: bool,
}

impl Runtime {
    pub fn read(root: &Path, path: PathBuf, depth: u8, kind: Kind, cache: &mut Cache) -> Self {
        let mut pe = Pe::open(&path).ok().flatten();
        let info = pe.as_mut().map(Version::read).unwrap_or_default();
        let mut item = Self {
            rel: path.strip_prefix(root).unwrap_or(&path).to_owned(),
            name: basename(&path).to_owned(),
            lower: basename(&path).to_lowercase(),
            bitness: pe.as_ref().and_then(|p| p.bitness(true, false)),
            version: info.number(),
            path,
            depth,
            kind,
            managed: false,
            evidence: Map::new(),
        };
        if kind == Kind::Upscaler {
            item.upscaler(&mut pe, &info);
        } else if let Some(role) = nvidia(&item.lower) {
            if !info.matches_nvidia(role) {
                item.evidence.insert("featureMismatch".into(), json!(true));
            } else if item.bitness == Some(64) {
                let flags = &mut item.evidence;
                match role {
                    "sr" | "rr" if !item.version.as_ref().is_some_and(|v| v.starts_with("1.")) => {
                        if ngx(pe.as_mut(), "D3D12") {
                            flags.insert("xeMfgNgxDx12".into(), json!(role));
                            if role == "sr" {
                                flags.insert("optiFgDx12Input".into(), json!("dlss"));
                            }
                        }
                        if ngx(pe.as_mut(), "VULKAN") {
                            flags.insert("xeMfgNgxVk".into(), json!(role));
                        }
                    }
                    "fg" if ngx(pe.as_mut(), "D3D12") => {
                        flags.insert("xeMfgNgxDx12".into(), json!("fg"));
                    }
                    "sl-fg"
                        if exports(pe.as_mut(), &["slGetPluginFunction"])
                            && cache
                                .markers(&item.path, &["slDLSSGGetState", "slDLSSGSetOptions"])
                                .len()
                                == 2 =>
                    {
                        flags.insert("xeMfgNgxDx12".into(), json!("fg"));
                    }
                    _ => {}
                }
            }
        }
        item
    }

    fn upscaler(&mut self, pe: &mut Option<Pe>, info: &Version) {
        let name = self.lower.as_str();
        let correct = info.matches_upscaler(name);
        let x64 = correct && self.bitness == Some(64);
        let xess = x64 && name == "libxess.dll";
        let fidelity = matches!(
            name,
            "amd_fidelityfx_dx12.dll"
                | "amd_fidelityfx_vk.dll"
                | "amd_fidelityfx_upscaler_dx12.dll"
                | "amd_fidelityfx_upscaler_vk.dll"
        );
        let generic = matches!(name, "amd_fidelityfx_dx12.dll" | "amd_fidelityfx_vk.dll");
        let ffx = x64
            && (fidelity || name == "amd_fidelityfx_framegeneration_dx12.dll")
            && exports(
                pe.as_mut(),
                &[
                    "ffxCreateContext",
                    "ffxDestroyContext",
                    "ffxConfigure",
                    "ffxDispatch",
                ],
            );
        let dx12 = (ffx && fidelity && name.ends_with("_dx12.dll"))
            || (xess && exports(pe.as_mut(), &["xessD3D12Execute", "xessGetVersion"]));
        let vk = (ffx && fidelity && name.ends_with("_vk.dll"))
            || (xess && exports(pe.as_mut(), &["xessVKExecute", "xessGetVersion"]));
        let opti = if dx12
            && xess
            && exports(
                pe.as_mut(),
                &[
                    "xessD3D12CreateContext",
                    "xessD3D12Init",
                    "xessDestroyContext",
                ],
            ) {
            Some("xess")
        } else if dx12 && fidelity && exports(pe.as_mut(), &["ffxQuery"]) {
            Some("ffx")
        } else {
            None
        };
        let flags = &mut self.evidence;
        if !correct || generic && !ffx {
            flags.insert("featureMismatch".into(), json!(true));
        }
        flags.insert("xeMfgDx12Input".into(), json!(dx12));
        flags.insert("optiFgDx12Input".into(), json!(opti));
        flags.insert("xeMfgVkInput".into(), json!(vk));
        if ffx && name == "amd_fidelityfx_framegeneration_dx12.dll" {
            flags.insert("classicFgInput".into(), json!("fsrfg"));
        }
        if x64
            && name == "libxess_fg.dll"
            && exports(
                pe.as_mut(),
                &[
                    "xefgSwapChainD3D12TagFrameResource",
                    "xefgSwapChainSetEnabled",
                    "xefgSwapChainGetVersion",
                ],
            )
        {
            flags.insert("classicFgInput".into(), json!("xefg"));
        }
    }

    pub fn flag(&self, key: &str) -> bool {
        self.evidence.get(key).is_some_and(|f| f == true)
    }
    pub fn input(&self, key: &str) -> Option<&str> {
        self.evidence.get(key).and_then(Value::as_str)
    }
    pub fn evidence_for_silent_exe(&self) -> bool {
        !self.flag("featureMismatch")
            && match self.kind {
                Kind::Dlss => nvidia(&self.lower).is_some(),
                Kind::Streamline => true,
                Kind::Upscaler => {
                    self.flag("xeMfgDx12Input")
                        || self.flag("xeMfgVkInput")
                        || (self.lower == "libxess_fg.dll"
                            && provides(
                                &self.path,
                                &["xefgSwapChainGetVersion", "xefgSwapChainDestroy"],
                            ))
                }
            }
    }
    pub fn managed_key(&self) -> String {
        self.rel.to_string_lossy().replace('\\', "/").to_lowercase()
    }
}

pub fn mark_managed(items: &mut [Runtime], managed: &HashSet<String>) {
    let mut companions = HashMap::new();
    for item in items.iter_mut() {
        item.managed = managed.contains(&item.managed_key());
        if item.kind == Kind::Upscaler
            && !item.managed
            && item.bitness == Some(64)
            && !item.flag("featureMismatch")
        {
            companions.insert(item.managed_key(), item.path.clone());
        }
    }
    for item in items.iter_mut().filter(|item| item.kind == Kind::Upscaler) {
        if item.managed || item.flag("featureMismatch") {
            item.evidence.insert("optiFgDx12Input".into(), Value::Null);
            continue;
        }
        if item.bitness != Some(64) {
            continue;
        }
        let sibling = |name: &str| {
            companions.get(
                &parent(&item.rel)
                    .join(name)
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_lowercase(),
            )
        };
        match item.lower.as_str() {
            "ffx_frameinterpolation_x64.dll" => {
                if let Some(backend) = sibling("ffx_backend_dx12_x64.dll")
                    && provides(
                        backend,
                        &[
                            "ffxReplaceSwapchainForFrameinterpolationDX12",
                            "ffxSetFrameGenerationConfigToSwapchainDX12",
                        ],
                    )
                    && provides(
                        &item.path,
                        &[
                            "ffxFrameInterpolationContextCreate",
                            "ffxFrameInterpolationDispatch",
                            "ffxFrameInterpolationContextDestroy",
                        ],
                    )
                {
                    item.evidence
                        .insert("classicFgInput".into(), json!("fsrfg30"));
                }
            }
            "ffx_fsr2_api_x64.dll" | "ffx_fsr3upscaler_x64.dll" => {
                let (kind, context, lib, entry) = if item.lower == "ffx_fsr2_api_x64.dll" {
                    (
                        "fsr2",
                        "ffxFsr2Context",
                        "ffx_fsr2_api_dx12_x64.dll",
                        "ffxFsr2GetInterfaceDX12",
                    )
                } else {
                    (
                        "fsr3",
                        "ffxFsr3UpscalerContext",
                        "ffx_backend_dx12_x64.dll",
                        "ffxGetInterfaceDX12",
                    )
                };
                let symbols = ["Create", "Dispatch", "Destroy"].map(|op| format!("{context}{op}"));
                if let Some(backend) = sibling(lib)
                    && Pe::open(&item.path)
                        .ok()
                        .flatten()
                        .is_some_and(|mut pe| pe.has_exports(&symbols, None))
                    && provides(backend, &[entry])
                {
                    item.evidence.insert("optiFgDx12Input".into(), json!(kind));
                }
            }
            _ => {}
        }
    }
}
