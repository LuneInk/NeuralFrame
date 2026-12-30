//! Resolve the bundled payload without loading its code. Listing a library
//! card only reads the SR version, while an install verifies the complete release.
use super::{LazyLock, Path, PathBuf, Value, Version, directory, json, runtime, storage};

pub static FEEDER: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../../src/core/feeder-release.json"
    ))
    .expect("built-in Feeder release")
});

fn streamline_dir(root: &Path) -> PathBuf {
    let dir = root.join("streamline");
    if dir.exists() { dir } else { root.to_owned() }
}

pub fn bundled_dlss_version(root: &Path) -> Option<String> {
    if root.as_os_str().is_empty() {
        return None;
    }
    Version::open(&streamline_dir(root).join("nvngx_dlss.dll")).number()
}

pub fn find_source_addon(root: &Path) -> Option<PathBuf> {
    for dir in [root.to_owned(), root.join("streamline")] {
        let Ok(entries) = directory::game_entries(&dir) else {
            continue;
        };
        let mut files = entries.files.iter().filter(|s| {
            s.to_ascii_lowercase().ends_with(".addon64")
                && !s.eq_ignore_ascii_case("renodx-dlss.addon64")
        });
        if let Some(name) = files
            .clone()
            .find(|s| s.eq_ignore_ascii_case("renodx-dlss5.addon64"))
            .or_else(|| files.next())
        {
            return Some(dir.join(name));
        }
    }
    let fallback = root.join(r"feeder\host64\renodx-dlss5.addon64");
    fallback.exists().then_some(fallback)
}

fn feeder(root: &Path) -> Value {
    let dir = root.join("feeder");
    let shader = dir.join("reshade-shaders");
    let layer = root.join("reshade-vulkan");
    let hashes = FEEDER["hashes"].as_object().expect("Feeder hash table");
    let verified = hashes
        .iter()
        .all(|(name, expected)| storage::sha256(&dir.join(name)).is_ok_and(|sha| expected == &sha));
    let shared = verified
        && dir.join(r"host64\renodx-dlss5.addon64").exists()
        && [
            "DLSS5_Feed.fx",
            "vort_Motion.fx",
            "ReShade.fxh",
            "ReShadeUI.fxh",
        ]
        .iter()
        .all(|name| shader.join("Shaders").join(name).exists());
    let ok32 = shared
        && dir.join("dlss5-feed.addon32").exists()
        && dir.join("dlss5-feed-host64.exe").exists()
        && shader.join(r"Shaders\Includes\vort_Defs.fxh").exists()
        && shader.join(r"Textures\vort_BlueNoise.png").exists();
    let ok64 = shared && dir.join("dlss5-feed.addon64").exists();
    let vulkan = [
        "ReShade64.dll",
        "ReShade64.json",
        "ReShade32.dll",
        "ReShade32.json",
    ]
    .iter()
    .all(|name| layer.join(name).exists());
    json!({
        "version":FEEDER["version"],"addon64":dir.join("dlss5-feed.addon64"),"addon32":dir.join("dlss5-feed.addon32"),
        "host64":dir.join("dlss5-feed-host64.exe"),"feedShader":shader.join(r"Shaders\DLSS5_Feed.fx"),
        "shaderRoot":shader,"hostAddon":dir.join(r"host64\renodx-dlss5.addon64"),
        "multipassAddon":dir.join(r"host64\renodx-dlss.addon64"),"dgVoodooDir":dir.join("dgvoodoo"),
        "preloader32":root.join(r"enhanced\zh-cn\winmm.dll"),"vulkanLayerDir":layer,
        "feedLayer64":dir.join("layer-x64"),"feedLayer32":dir.join("layer-x86"),
        "releaseVerified":verified,"ok32":ok32,"ok64":ok64,"vulkanOk":vulkan,"ok":ok32 && ok64
    })
}

pub fn scan_source(root: &Path) -> Value {
    let dir = streamline_dir(root);
    let Ok(entries) = directory::game_entries(&dir) else {
        return json!({"ok":false,"reason":"sourceMissing"});
    };
    let mut payload = vec![];
    let mut version = None;
    let mut neural = false;
    for name in entries.files {
        if !matches!(
            runtime::kind(&name.to_ascii_lowercase()),
            Some(runtime::Kind::Dlss | runtime::Kind::Streamline)
        ) {
            continue;
        }
        let path = dir.join(&name);
        let current = Version::open(&path).number();
        if name.eq_ignore_ascii_case("nvngx_dlss.dll") {
            version = current.clone();
        }
        neural |= name.eq_ignore_ascii_case("nvngx_dlssnr.dll");
        payload.push(json!({"name":name,"path":path,"version":current}));
    }
    json!({"ok":!payload.is_empty(),"reason":payload.is_empty().then_some("sourceEmpty"),
        "dir":dir,"payloadRoot":root,"addon":find_source_addon(root),"payload":payload,
        "hasNeuralRendering":neural,"feeder":feeder(root),"dlssVersion":version})
}
