//! Renderer evidence ordered by authority. Imports, known engine dispatchers,
//! literal API names, locally imported modules, then explicit EXE suffixes.
use super::{basename, cache::Cache, parent, read_text, version::Version};
use crate::{directory, pe::Pe, storage};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::library) enum Api {
    Dx12,
    Dx11,
    Dx11Or12,
    Dxgi,
    Dx10,
    Dx9,
    Dx8,
    Ddraw,
    Vulkan,
    OpenGl,
}

impl Api {
    pub fn code(self) -> &'static str {
        match self {
            Self::Dx12 | Self::Dx11 | Self::Dx11Or12 | Self::Dxgi => "dxgi",
            Self::Dx10 => "d3d10",
            Self::Dx9 => "d3d9",
            Self::Dx8 => "d3d8",
            Self::Ddraw => "ddraw",
            Self::Vulkan => "vulkan",
            Self::OpenGl => "opengl",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Dx12 => "DirectX 12",
            Self::Dx11 => "DirectX 11",
            Self::Dx11Or12 => "DirectX 11/12",
            Self::Dxgi => "DirectX (DXGI)",
            Self::Dx10 => "DirectX 10",
            Self::Dx9 => "DirectX 9",
            Self::Dx8 => "DirectX 8",
            Self::Ddraw => "DirectDraw",
            Self::Vulkan => "Vulkan",
            Self::OpenGl => "OpenGL",
        }
    }
    pub fn choice(self) -> Value {
        json!({"api":self.code(),"label":self.label()})
    }
    pub fn from_emulator(code: &str) -> Option<Self> {
        match code {
            "dxgi" => Some(Self::Dx11Or12),
            "vulkan" => Some(Self::Vulkan),
            "opengl" => Some(Self::OpenGl),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Detection {
    pub api: Api,
    pub via: String,
}
impl Detection {
    pub fn new(api: Api, via: impl Into<String>) -> Self {
        Self {
            api,
            via: via.into(),
        }
    }
}

static NOT_RENDERER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^(?:libglesv2|libegl|libcef|chrome_elf|cef|sciter.*|coherent.*|ultralight.*|awesomium.*|webview2loader|bink.*|smackw32|mss32|mss64|winmm|fmod.*|openal32|wrap_oal|xaudio2_.*|dsound|ak.*|cri_ware.*|avcodec.*|avformat.*|avutil.*|swscale.*|libvlc.*|physx.*|nxcharacter.*|apex_.*|cudart.*|havok.*|embree.*|tbb.*|xinput.*|dinput.*|sdl2_.*|dbghelp|symsrv|bugsplat.*|crash.*|sysinfo.*|xlive|gfwlivesdk|paul|uplay_.*|ubiorbitapi.*|d3dcompiler_[0-9]+|dxcompiler|dxil|vulkan-1|opengl32|d3d[0-9]+|d3d[0-9]+core|dxgi|ddraw|d3dimm|nvngx.*|sl\..*|amd_.*|ffx_.*|reshade[0-9]*|dlss5.*|dgvoodoo.*|qt[0-9].*|mono.*|steam_api.*|galaxy.*|eossdk.*|discord.*|gameoverlayrenderer.*|renodx.*)\.dll$"
).unwrap()
});

pub fn excluded(name: &str) -> bool {
    static SDK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:_nvngx|libxess(?:_[a-z0-9_]+)?|libxell)\.dll$").unwrap()
    });
    NOT_RENDERER.is_match(name) || SDK.is_match(name)
}

pub fn unsupported(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("rendersystem")
}

const MARKERS: &[&str] = &[
    "D3D12CreateDevice",
    "D3D12SDKPath",
    "D3D12SDKVersion",
    "D3D11CreateDevice",
    "D3D10CreateDevice",
    "DirectDrawCreateEx",
    "DirectDrawCreate",
    "Direct3DCreate9",
    "Direct3DCreate8",
    "CreateDXGIFactory",
    "vkCreateInstance",
    "wglCreateContext",
];

fn imports(names: &[String]) -> Option<Api> {
    [
        ("d3d12.dll", Api::Dx12),
        ("d3d11.dll", Api::Dx11),
        ("d3d10.dll", Api::Dx10),
        ("d3d10_1.dll", Api::Dx10),
        ("dxgi.dll", Api::Dxgi),
        ("vulkan-1.dll", Api::Vulkan),
        ("d3d9.dll", Api::Dx9),
        ("d3d8.dll", Api::Dx8),
        ("ddraw.dll", Api::Ddraw),
        ("opengl32.dll", Api::OpenGl),
    ]
    .into_iter()
    .find_map(|(name, api)| names.iter().any(|s| s == name).then_some(api))
}

fn markers(names: &[String]) -> Option<Api> {
    [
        ("D3D12CreateDevice", Api::Dx12),
        ("D3D12SDKPath", Api::Dx12),
        ("D3D12SDKVersion", Api::Dx12),
        ("D3D11CreateDevice", Api::Dx11),
        ("D3D10CreateDevice", Api::Dx10),
        ("CreateDXGIFactory", Api::Dxgi),
        ("Direct3DCreate9", Api::Dx9),
        ("Direct3DCreate8", Api::Dx8),
        ("DirectDrawCreateEx", Api::Ddraw),
        ("DirectDrawCreate", Api::Ddraw),
        ("vkCreateInstance", Api::Vulkan),
        ("wglCreateContext", Api::OpenGl),
    ]
    .into_iter()
    .find_map(|(name, api)| names.iter().any(|s| s == name).then_some(api))
}

fn filename(name: &str) -> Option<Api> {
    static PATTERNS: LazyLock<Vec<(Regex, Api)>> = LazyLock::new(|| {
        [
            ("(?:d3d|dx)12", Api::Dx12),
            ("(?:d3d|dx)11", Api::Dx11),
            ("(?:d3d|dx)10", Api::Dx10),
            ("(?:d3d|dx)9", Api::Dx9),
            ("(?:d3d|dx)8", Api::Dx8),
            ("ddraw", Api::Ddraw),
            ("vulkan", Api::Vulkan),
            ("(?:ogl|opengl)", Api::OpenGl),
        ]
        .into_iter()
        .map(|(tag, api)| {
            (
                Regex::new(&format!(r"(?i)(?:^|[_-]){tag}(?:[_-]|\.|$)")).unwrap(),
                api,
            )
        })
        .collect()
    });
    PATTERNS
        .iter()
        .find_map(|(pattern, api)| pattern.is_match(name).then_some(*api))
}

pub fn rdr2() -> Api {
    static SETTING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<API[^>]*>([^<]*)</API>").unwrap());
    let mut roots = vec![];
    if let Some(home) = env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .or_else(std::env::home_dir)
    {
        roots.push(home.join("Documents"));
        roots.push(home.join(r"OneDrive\Documents"));
    }
    if let Some(drive) = env::var_os("OneDrive") {
        roots.push(PathBuf::from(drive).join("Documents"));
    }
    for dir in roots {
        if let Some(text) =
            read_text(&dir.join(r"Rockstar Games\Red Dead Redemption 2\Settings\system.xml"))
            && let Some(found) = SETTING.captures(&text)
        {
            return if found[1].to_ascii_lowercase().contains("vulkan") {
                Api::Vulkan
            } else {
                Api::Dx12
            };
        }
    }
    Api::Dx12
}

fn engine_modules(name: &str) -> &'static [&'static str] {
    match name {
        "hl.exe" => &["hw.dll"],
        "hl2.exe" => &[
            "bin/shaderapidx9.dll",
            "bin/engine.dll",
            "bin/x64/shaderapidx9.dll",
            "bin/x64/engine.dll",
        ],
        "left4dead2.exe" => &["bin/shaderapidx9.dll", "bin/engine.dll"],
        "killingfloor.exe" => &["D3D9Drv.dll", "D3DDrv.dll", "OpenGLDrv.dll"],
        "farcry5.exe" => &["FC_m64.dll"],
        "watch_dogs.exe" => &["Disrupt_b64.dll"],
        "kingdomcome.exe" => &["WHGame.dll"],
        "xrengine.exe" => &[
            "xrRender_R4.dll",
            "xrRender_R3.dll",
            "xrRender_R2.dll",
            "xrRender_R1.dll",
        ],
        "portal2.exe" => &["bin/shaderapidx9.dll", "bin/x64/shaderapidx9.dll"],
        "csgo.exe" => &["bin/shaderapidx9.dll"],
        "garrysmod.exe" => &["bin/shaderapidx9.dll", "bin/win64/shaderapidx9.dll"],
        "maxpayne.exe" | "maxpayne2.exe" => &["e2driver/e2_d3d8_driver_mfc.dll"],
        _ => &[],
    }
}

fn module(file: &Path, bitness: u32) -> Option<Pe> {
    let pe = Pe::open(file).ok().flatten()?;
    (pe.bitness(true, false) == Some(bitness)).then_some(pe)
}

/// Prefer Unity's runtime DXGI entry points to its legacy OpenGL import.
pub fn evidence(file: &Path, pe: &mut Pe, cache: &mut Cache, unity: bool) -> (Option<Api>, bool) {
    let names = pe.imports().unwrap_or_default();
    let imported = imports(&names);
    let api = if unity {
        let found = cache.markers(file, MARKERS);
        let dx11 = names.iter().any(|v| v == "d3d11.dll")
            || found.iter().any(|v| v == "D3D11CreateDevice");
        let dx12 = names.iter().any(|v| v == "d3d12.dll")
            || found.iter().any(|v| v == "D3D12CreateDevice");
        if dx11 && dx12 {
            Some(Api::Dx11Or12)
        } else {
            markers(&found).or(imported)
        }
    } else {
        imported.or_else(|| markers(&cache.markers(file, MARKERS)))
    };
    (api, imported.is_some())
}

fn engine(file: &Path, bitness: u32, cache: &mut Cache) -> Option<Detection> {
    let dir = parent(file);
    for &rel in engine_modules(&basename(file).to_ascii_lowercase()) {
        let Ok(path) = storage::checked_child(dir, rel) else {
            continue;
        };
        let Some(mut pe) = module(&path, bitness) else {
            continue;
        };
        if let Some(api) = evidence(&path, &mut pe, cache, false)
            .0
            .or_else(|| filename(basename(&path)))
        {
            return Some(Detection::new(api, format!("engine-module:{rel}")));
        }
    }
    for name in ["e2driver", "drivers", "driver", "renderers"] {
        let path = dir.join(name);
        if !path.is_dir() || storage::checked_child(dir, name).is_err() {
            continue;
        }
        let Ok(items) = directory::game_entries(&path) else {
            continue;
        };
        for entry in items.files {
            if !entry.to_ascii_lowercase().ends_with(".dll")
                || NOT_RENDERER.is_match(&entry)
                || unsupported(&entry)
            {
                continue;
            }
            let Some(expected) = filename(&entry) else {
                continue;
            };
            let full = path.join(&entry);
            let Some(mut pe) = module(&full, bitness) else {
                continue;
            };
            if let Some(api) = evidence(&full, &mut pe, cache, false).0
                && expected.code() == api.code()
            {
                return Some(Detection::new(api, format!("engine-module:{name}/{entry}")));
            }
        }
    }
    None
}

pub(super) fn detect(
    file: &Path,
    mut pe: Option<&mut Pe>,
    cache: &mut Cache,
    siblings: &[String],
) -> Option<Detection> {
    let names = pe
        .as_mut()
        .and_then(|p| p.imports().ok())
        .unwrap_or_default();
    if let Some(api) = imports(&names) {
        return Some(Detection::new(api, "imports"));
    }
    let bitness = pe.and_then(|p| p.bitness(false, true));
    if let Some(bits) = bitness
        && let Some(profile) = engine(file, bits, cache)
    {
        return Some(profile);
    }
    if let Some(api) = markers(&cache.markers(file, MARKERS)) {
        return Some(Detection::new(api, "strings"));
    }
    if let Some(bits) = bitness {
        for name in names.iter().take(80) {
            if name.contains(['/', '\\', ':', '\0'])
                || excluded(name)
                || unsupported(name)
                || (name.ends_with(".dll")
                    && !siblings.iter().any(|s| s.eq_ignore_ascii_case(name)))
            {
                continue;
            }
            let sibling = parent(file).join(name);
            let Some(mut other) = module(&sibling, bits) else {
                continue;
            };
            if let Some(api) = evidence(&sibling, &mut other, cache, name == "unityplayer.dll").0 {
                return Some(Detection::new(api, format!("module:{name}")));
            }
        }
    }
    filename(basename(file)).map(|api| Detection::new(api, "filename"))
}

pub fn wrapper(file: &Path, bits: u32, cache: &mut Cache) -> bool {
    let Some(mut pe) = module(file, bits) else {
        return false;
    };
    let version = Version::read(&mut pe);
    if version.mentions("ReShade") {
        return false;
    }
    if version.mentions("DXVK") || version.mentions("vkd3d") {
        return true;
    }
    let found = cache.markers(file, &["DXVK", "vkd3d", "vkGetInstanceProcAddr", "ReShade"]);
    let has = |name: &str| found.iter().any(|s| s == name);
    !has("ReShade") && has("vkGetInstanceProcAddr") && (has("DXVK") || has("vkd3d"))
}

pub fn wrapped(dir: &Path, bits: u32, api: Api, cache: &mut Cache, dlls: &[String]) -> bool {
    let mut check = |name: &str| {
        dlls.iter()
            .find(|s| s.eq_ignore_ascii_case(name))
            .is_some_and(|s| wrapper(&dir.join(s), bits, cache))
    };
    match api {
        Api::Dx11Or12 => check("dxgi.dll") || (check("d3d11.dll") && check("d3d12.dll")),
        Api::Dx11 => check("d3d11.dll") || check("dxgi.dll"),
        Api::Dx12 => check("d3d12.dll") || check("dxgi.dll"),
        Api::Dxgi => check("d3d12.dll") || check("d3d11.dll") || check("dxgi.dll"),
        Api::Dx10 => check("d3d10.dll") || check("d3d10_1.dll"),
        Api::Dx9 => check("d3d9.dll"),
        Api::Dx8 => check("d3d8.dll"),
        Api::Ddraw => check("ddraw.dll"),
        _ => false,
    }
}

pub fn score(name: &str, api: Api, imported: bool, size: u64, exes: &[&str]) -> u64 {
    static RENDER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)engine|render|d3d|dx|gfx|graphic|shader|video|client").unwrap()
    });
    let mut score = if imported { 2000 } else { 200 };
    if api != Api::Ddraw {
        score += 500;
    }
    if RENDER.is_match(name) {
        score += 1000;
    }
    let lower = name.to_lowercase();
    for exe in exes {
        let value = exe.strip_suffix(".exe").unwrap_or(exe).to_lowercase();
        let stem = value
            .strip_suffix('f')
            .map_or(value.as_str(), |s| s.strip_suffix(['_', '-']).unwrap_or(s));
        if stem.encode_utf16().count() >= 3 && lower.contains(stem) {
            score += 800;
            break;
        }
    }
    score + (size / 65536).min(400)
}
