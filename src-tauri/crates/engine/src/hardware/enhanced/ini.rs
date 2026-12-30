//! ReShade and Feeder INI edits. ReShade preset keys can occur before the
//! first section. Keep unrelated lines, mixed-case keys and custom settings.
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

pub fn decode(bytes: &[u8]) -> String {
    if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let words = wide
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>();
        String::from_utf16_lossy(&words)
    } else {
        String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .into_owned()
    }
}

pub fn read(path: &Path) -> String {
    fs::read(path).map(|b| decode(&b)).unwrap_or_default()
}

fn header(line: &str) -> Option<&str> {
    without_bom(line)
        .trim()
        .strip_prefix('[')?
        .strip_suffix(']')
        .filter(|v| !v.is_empty())
}
fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}
fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}
fn lines(text: &str) -> Vec<String> {
    text.replace("\r\n", "\n")
        .split('\n')
        .map(str::to_owned)
        .collect()
}

fn bounds(lines: &[String], section: &str) -> Option<Range<usize>> {
    let start = if section.is_empty() {
        0
    } else {
        lines
            .iter()
            .position(|line| header(line).is_some_and(|h| h.eq_ignore_ascii_case(section)))?
            + 1
    };
    let end = (start..lines.len())
        .find(|i| header(&lines[*i]).is_some())
        .unwrap_or(lines.len());
    Some(start..end)
}

pub fn get<'a>(text: &'a str, section: &str, key: &str) -> Option<&'a str> {
    let mut active = section.is_empty();
    for line in without_bom(text).lines() {
        if let Some(h) = header(line) {
            if active {
                break;
            }
            active = h.eq_ignore_ascii_case(section);
        } else if active
            && let Some((name, value)) = line.split_once('=')
            && !name.trim_start().starts_with([';', '#'])
            && name.trim().eq_ignore_ascii_case(key)
        {
            return Some(value.trim());
        }
    }
    None
}

fn replace(line: &mut String, key: &str, value: &str) -> bool {
    let Some((name, data)) = line.split_once('=') else {
        return false;
    };
    if !without_bom(name).trim().eq_ignore_ascii_case(key) {
        return false;
    }
    line.truncate(line.len() - data.trim_start().len());
    line.push_str(value);
    true
}

pub fn set(text: &str, section: &str, key: &str, value: &str) -> String {
    let nl = newline(text);
    let mut lines = lines(without_bom(text));
    if let Some(range) = bounds(&lines, section) {
        let end = range.end;
        if !lines[range]
            .iter_mut()
            .any(|line| replace(line, key, value))
        {
            lines.insert(end, format!("{key}={value}"));
        }
    } else {
        if lines.last().is_some_and(|line| !line.is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("[{section}]"));
        lines.push(format!("{key}={value}"));
    }
    let mut result = lines.join(nl);
    result.truncate(result.trim_end_matches(['\r', '\n']).len());
    result.push_str(nl);
    result
}

pub fn edit_field(
    text: &str,
    section: &str,
    key: &str,
    value: Option<&str>,
    created: &mut Vec<String>,
) -> String {
    let nl = newline(text);
    let trailing = text.ends_with('\n');
    let mut lines = if text.is_empty() { vec![] } else { lines(text) };
    if trailing {
        lines.pop();
    }
    if let Some(range) = bounds(&lines, section) {
        let index = range.clone().find(|i| {
            lines[*i]
                .split_once('=')
                .is_some_and(|(k, _)| without_bom(k).trim().eq_ignore_ascii_case(key))
        });
        match (index, value) {
            (Some(i), Some(value)) => {
                replace(&mut lines[i], key, value);
            }
            (None, Some(value)) => lines.insert(range.end, format!("{key}={value}")),
            (Some(i), None) => {
                lines.remove(i);
                if !section.is_empty()
                    && created.iter().any(|s| s == section)
                    && !lines[range.start..range.end - 1]
                        .iter()
                        .any(|s| !s.trim().is_empty())
                {
                    lines.remove(range.start - 1);
                }
            }
            (None, None) => {}
        }
    } else if let Some(value) = value {
        lines.push(format!("[{section}]"));
        lines.push(format!("{key}={value}"));
        if !created.iter().any(|s| s == section) {
            created.push(section.to_owned());
        }
    } else {
        return text.to_owned();
    }
    let mut result = lines.join(nl);
    if !lines.is_empty() && trailing {
        result.push_str(nl);
    }
    result
}

pub fn set_early_addon(text: &str, addon: &str, enabled: bool) -> String {
    let current = get(text, "ADDON", "LoadFromDllMain").unwrap_or_default();
    let mut entries = if current.is_empty() {
        vec![]
    } else {
        current.split(',').collect::<Vec<_>>()
    };
    let matches = |s: &&str| {
        let value = s.trim();
        value
            .strip_prefix(".\\")
            .or_else(|| value.strip_prefix("./"))
            .unwrap_or(value)
            .eq_ignore_ascii_case(addon)
    };
    if entries.iter().any(matches) == enabled {
        return text.to_owned();
    }
    if enabled {
        entries.push(addon);
    } else {
        entries.retain(|s| !matches(s));
    }
    set(text, "ADDON", "LoadFromDllMain", &entries.join(","))
}

fn basename(item: &str) -> String {
    item.trim()
        .trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default()
        .to_lowercase()
}

pub fn enable_addons(text: &str, names: &[&str]) -> String {
    let mut enabled = Vec::new();
    for name in names {
        let file = basename(name);
        if let Some(stem) = [".addon32", ".addon64", ".addon"]
            .into_iter()
            .find_map(|suffix| file.strip_suffix(suffix))
        {
            enabled.push(stem.to_owned());
        }
        enabled.push(file);
    }
    let mut section = "";
    let mut result = String::with_capacity(text.len());
    for chunk in text.split_inclusive('\n') {
        let line = chunk
            .strip_suffix("\r\n")
            .or_else(|| chunk.strip_suffix('\n'))
            .unwrap_or(chunk);
        if let Some(h) = header(without_bom(line)) {
            section = h.trim();
        }
        if (section.is_empty() || section.eq_ignore_ascii_case("addon"))
            && let Some((key, value)) = line.split_once('=')
            && without_bom(key)
                .trim()
                .eq_ignore_ascii_case("DisabledAddons")
        {
            let data = value.trim_start_matches([' ', '\t']);
            let kept = data
                .split(',')
                .filter(|v| !enabled.contains(&basename(v)))
                .collect::<Vec<_>>();
            result.push_str(&line[..line.len() - data.len()]);
            result.push_str(&kept.join(","));
            result.push_str(&chunk[line.len()..]);
        } else {
            result.push_str(chunk);
        }
    }
    result
}

fn split_entries(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|s| !s.is_empty())
}

pub fn configure_search_path(value: &str, required: &str) -> String {
    fn base(text: &str) -> String {
        text.strip_suffix("\\**")
            .unwrap_or(text)
            .trim_end_matches('\\')
            .to_lowercase()
    }
    let mut paths = vec![required.to_owned()];
    let target = base(required);
    for item in split_entries(value) {
        let mut path = item.replace('/', "\\");
        while path.ends_with("\\**\\**") {
            path.truncate(path.len() - 3);
        }
        if base(&path) != target {
            paths.push(path);
        }
    }
    paths.join(",")
}

fn provider_definition(text: &str, section: &str, provider: u32) -> String {
    let key = "PreprocessorDefinitions";
    let mut entries = vec![format!("DLSS5_MV_PROVIDER={provider}")];
    entries.extend(
        split_entries(get(text, section, key).unwrap_or_default())
            .filter(|s| {
                !s.split('=')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("DLSS5_MV_PROVIDER")
            })
            .map(str::to_owned),
    );
    set(text, section, key, &entries.join(","))
}

fn set_many(mut text: String, section: &str, pairs: &[(&str, &str)]) -> String {
    for (key, value) in pairs {
        text = set(&text, section, key, value);
    }
    text
}

pub fn configure_game_reshade(text: &str, provider: u32) -> String {
    let mut out = text.to_owned();
    for (key, required) in [
        ("EffectSearchPaths", r".\reshade-shaders\Shaders\**"),
        ("TextureSearchPaths", r".\reshade-shaders\Textures\**"),
    ] {
        let value = configure_search_path(get(&out, "GENERAL", key).unwrap_or_default(), required);
        out = set(&out, "GENERAL", key, &value);
    }
    let preset = get(&out, "GENERAL", "PresetPath")
        .filter(|s| !s.is_empty())
        .unwrap_or(r".\ReShadePreset.ini");
    out = set(&out, "GENERAL", "PresetPath", preset);
    out = set_many(
        out,
        "GENERAL",
        &[
            ("StartupPresetPath", ""),
            ("NoReloadOnInit", "0"),
            ("SkipLoadingDisabledEffects", "1"),
        ],
    );
    out = provider_definition(&out, "GENERAL", provider);
    set(&out, "ADDON", "AddonPath", ".\\")
}

pub fn configure_host_reshade(text: &str) -> String {
    configure_consumer(&set(text, "ADDON", "AddonPath", ".\\"), true, false)
}

pub fn configure_consumer(text: &str, host: bool, xenia: bool) -> String {
    const SECTION: &str = "RenoDX.DLSS5";
    let mut out = set_many(
        text.to_owned(),
        SECTION,
        &[
            ("EnableHooks", "2"),
            ("NeuralUplift", "1"),
            ("NREnableUpscaling", "0"),
        ],
    );
    for (key, value) in [
        ("ConfigVersion", "7"),
        ("NRIntensity", "1"),
        ("NRPasses", "1"),
        ("NRPreset", "0"),
        ("NRStyle", "0"),
    ] {
        if get(&out, SECTION, key).is_none() {
            out = set(&out, SECTION, key, value);
        }
    }
    if host {
        out = set(&out, SECTION, "NRToggleKey", "0");
    }
    if get(&out, SECTION, "NRStyle") == Some("2") {
        out = set(&out, SECTION, "NRStyle", "0");
    }
    if xenia {
        out = set_many(
            out,
            SECTION,
            &[("NRAutoMask", "1"), ("NRUICorrection", "1")],
        );
    }
    out
}

pub fn configure_preset(text: &str, provider: u32, xenia: bool) -> String {
    let technique = if provider == 3 {
        "Lumenite_Kernel@lumenite_Kernel.fx"
    } else {
        "vort_MotionEffects@vort_Motion.fx"
    };
    let mut out = text.to_owned();
    for key in ["Techniques", "TechniqueSorting"] {
        let mut next = vec![technique, "DLSS5_Feed@DLSS5_Feed.fx"];
        next.extend(
            split_entries(get(&out, "", key).unwrap_or_default()).filter(|item| {
                let name = item.split('@').next().unwrap_or_default().trim();
                ![
                    "Lumenite_Kernel",
                    "Lumenite_QuantMotion",
                    "vort_MotionEffects",
                    "DLSS5_Feed",
                    "Launchpad",
                ]
                .iter()
                .any(|old| old.eq_ignore_ascii_case(name))
            }),
        );
        out = set(&out, "", key, &next.join(","));
    }
    out = provider_definition(&out, "", provider);
    out = provider_definition(&out, "DLSS5_Feed.fx", provider);
    if xenia {
        out = set_many(
            out,
            "DLSS5_Feed.fx",
            &[
                ("GEOM_ENABLE", "0"),
                ("MV_VALIDATE", "1"),
                ("VALIDATE_STATIC", "1"),
                ("VALIDATE_LUMA", "1"),
                ("VALIDATE_DEPTH", "1"),
                ("VALIDATE_MV", "1"),
                ("MASK_STRENGTH", "1.0"),
            ],
        );
    }
    out.replace("\r\n", "\n")
        .trim_end_matches('\n')
        .replace('\n', "\r\n")
        + "\r\n"
}

pub fn configure_feed(text: &str) -> String {
    const DEFAULTS: [(&str, &str); 16] = [
        ("enabled", "1"),
        ("mode", "2"),
        ("hdr", "-1"),
        ("depth_inverted", "-1"),
        ("flags", "-1"),
        ("reset_every", "0"),
        ("warmup_rebuild", "180"),
        ("rebuild", "0"),
        ("log_frames", "3"),
        ("create_delay", "60"),
        ("preset", "0"),
        ("work_resolution", "100"),
        ("mv_scale_x", "1.000"),
        ("mv_scale_y", "1.000"),
        ("host_window", "0"),
        ("async_home", "1"),
    ];
    let mut seen = [false; DEFAULTS.len()];
    let mut out = lines(text);
    if out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    for line in &mut out {
        if let Some((key, value)) = line.split_once('=')
            && let Some(index) = DEFAULTS
                .iter()
                .position(|(k, _)| key.trim().eq_ignore_ascii_case(k))
        {
            seen[index] = true;
            *line = format!("{}={}", DEFAULTS[index].0, value.trim());
        }
    }
    for (index, (key, value)) in DEFAULTS.iter().enumerate() {
        if !seen[index] {
            out.push(format!("{key}={value}"));
        }
    }
    out.join("\r\n") + "\r\n"
}

pub fn configure_dg_voodoo(text: &str, bits: u32, preserve: bool) -> String {
    let mut out = set_many(
        text.to_owned(),
        "General",
        &[("OutputAPI", "d3d11_fl11_0"), ("CaptureMouse", "false")],
    );
    out = set_many(
        out,
        "DirectX",
        &[("DisableAndPassThru", "false"), ("VideoCard", "internal3D")],
    );
    let small = bits == 32;
    let mb = get(&out, "DirectX", "VRAM")
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| preserve && *v > 0.0 && *v < if small { 2048.0 } else { 65536.0 });
    let vram = mb
        .unwrap_or(if small { 1024.0 } else { 4096.0 })
        .to_string();
    out = set_many(
        out,
        "DirectX",
        &[("VRAM", &vram), ("dgVoodooWatermark", "false")],
    );
    if small {
        if !preserve || get(&out, "GeneralExt", "FullscreenAttributes").is_none_or(str::is_empty) {
            out = set(&out, "GeneralExt", "FullscreenAttributes", "fake");
        }
        let key = "ExtraEnumeratedResolutions";
        let mut resolutions = vec![];
        for value in split_entries(get(&out, "DirectXExt", key).unwrap_or_default()).chain([
            "640x480", "800x600", "1024x768", "1280x720", "1280x960", "1600x900",
        ]) {
            if !resolutions.contains(&value) {
                resolutions.push(value);
            }
        }
        out = set(&out, "DirectXExt", key, &resolutions.join(", "));
    }
    out
}

pub fn preset_path(dir: &Path, text: &str) -> PathBuf {
    let value = get(text, "GENERAL", "PresetPath")
        .filter(|s| !s.is_empty())
        .unwrap_or(r".\ReShadePreset.ini");
    let path = dir.join(value.strip_prefix(".\\").unwrap_or(value));
    std::path::absolute(&path).unwrap_or(path)
}
