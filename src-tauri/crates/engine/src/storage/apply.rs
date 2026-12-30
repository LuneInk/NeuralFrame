//! Shared installation steps. Both route installation and the advanced panel
//! use the same transaction, including component overrides and backup records.
use super::{
    journal::{JournalError, child, key},
    transaction::{Transaction, set_installed_hash},
};
mod feeder;
mod host;
pub use feeder::{install_feeder, prepare_feeder, reshade_setup};
mod native;
use crate::{hardware::enhanced::ini, library::version::Version, pe::Pe, runtime};
use anyhow::{Result, ensure};
pub use host::{assert_loader_compatible, hook_for_api, inspect_reshade};
pub use native::install_native;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

static DEPENDENCIES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../src/core/runtime-dependencies.json"
    ))
    .expect("runtime dependencies")
});
pub static DGVOODOO: LazyLock<Value> = LazyLock::new(|| DEPENDENCIES["dgvoodoo"].clone());
pub static LUMENITE: LazyLock<Value> = LazyLock::new(|| DEPENDENCIES["lumenite"].clone());

fn fail(code: &'static str) -> anyhow::Error {
    JournalError::Rejected(code, code.into()).into()
}
fn bitness(file: &Path, dll_only: bool) -> Option<u32> {
    Pe::open(file).ok()??.bitness(dll_only, false)
}
fn version_string(value: &str) -> Option<&str> {
    static VERSION: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\d+\.\d+\.\d+(?:\.\d+)?").unwrap());
    VERSION.find(value).map(|v| v.as_str())
}
fn newer_than(left: &str, right: &str) -> bool {
    fn numbers(raw: &str) -> Option<[u64; 4]> {
        let mut result = [0; 4];
        for (out, n) in result.iter_mut().zip(version_string(raw)?.split('.')) {
            *out = n.parse().ok()?
        }
        Some(result)
    }
    numbers(left)
        .zip(numbers(right))
        .is_some_and(|(a, b)| a > b)
}
fn was_added(manifest: &Value, rel: &str) -> bool {
    let rel = key(Path::new(rel));
    rows(&manifest["added"])
        .iter()
        .any(|r| key(Path::new(text(r))) == rel)
}
fn recorded(manifest: &Value, rel: &str) -> bool {
    was_added(manifest, rel)
        || rows(&manifest["replaced"])
            .iter()
            .any(|r| key(Path::new(text(&r["rel"]))) == key(Path::new(rel)))
}
pub fn set_aside_rivals(
    tx: &mut Transaction,
    manifest: &mut Value,
    dir: &Path,
    keep: &str,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    for file in tx.read_dir(dir).unwrap_or_default() {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let lower = name.to_lowercase();
        if !lower.starts_with("renodx-dlss")
            || !lower.ends_with(".addon64")
            || name.eq_ignore_ascii_case(keep)
        {
            continue;
        }
        let ours = was_added(manifest, &tx.relative(&file)?);
        let rel = tx.track_before_write(manifest, &file, &json!({"kind":"addon"}), None)?;
        tx.save_manifest(manifest)?;
        tx.remove(&file)?;
        log(
            json!({"code":if ours{"deleted"}else{"rivalConsumerSetAside"},"params":{"rel":rel,"name":name}}),
        )
    }
    Ok(())
}
pub fn retire_old_shader_compiler(
    tx: &mut Transaction,
    manifest: &mut Value,
    bin: &Path,
    log: &mut dyn FnMut(Value),
) -> Result<bool> {
    fn old(value: &str) -> bool {
        value
            .split_once('.')
            .and_then(|(s, _)| s.parse::<u32>().ok())
            .is_some_and(|n| n < 10)
    }
    let file = child(bin, "D3DCompiler_47.dll")?;
    let Some(version) = tx
        .effective(&file)
        .and_then(|file| Version::open(&file).number())
        .filter(|s| old(s))
    else {
        return Ok(false);
    };
    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32/D3DCompiler_47.dll");
    if !system.is_file() || Version::open(&system).number().is_some_and(|s| old(&s)) {
        return Ok(false);
    }
    let rel = tx.track_before_write(
        manifest,
        &file,
        &json!({"oldVersion":version,"kind":"shaderCompiler"}),
        None,
    )?;
    tx.save_manifest(manifest)?;
    tx.remove(&file)?;
    log(json!({"code":"oldShaderCompiler","params":{"rel":rel,"version":version}}));
    Ok(true)
}

pub fn ensure_dg_voodoo(_tx: &Transaction, profile: &Path, _payload: &Path) -> Result<PathBuf> {
    let base = format!("components/dgVoodoo2-{}", text(&DGVOODOO["version"]));
    let dir = child(profile, &base)?;
    let archive = child(profile, &format!("{base}.zip"))?;
    if super::sha256(&archive).is_ok_and(|v| v == DGVOODOO["sha256"])
        && super::proof::valid(&dir, text(&DGVOODOO["sha256"]), &[])
    {
        return Ok(dir);
    }
    Err(runtime::Missing::new(vec!["dgvoodoo".into()], Vec::new()).into())
}

pub fn ensure_lumenite(
    tx: &mut Transaction,
    profile: &Path,
    optional: bool,
) -> Result<Option<PathBuf>> {
    let dir = child(
        profile,
        &format!("components/LumeniteFX-{}", &text(&LUMENITE["commit"])[..8]),
    )?;
    let mut found = None;
    if child(&dir, ".verified")?.is_file()
        && super::proof::valid(&dir, text(&LUMENITE["sha256"]), &[])
    {
        found = tx
            .read_dir(&dir)?
            .into_iter()
            .find(|p| p.join("Shaders").is_dir());
    }
    if optional && tx.optional_fallback("lumenite", found.is_some())? {
        return Ok(None);
    }
    if found.is_some() {
        return Ok(found);
    }
    Err(runtime::Missing::new(vec!["lumenite".into()], Vec::new()).into())
}

fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn plugin(name: &str) -> bool {
    let value = name.to_ascii_lowercase();
    value
        .strip_prefix("sl.")
        .and_then(|s| s.strip_suffix(".dll"))
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_'))
}

pub fn install_multipass_streamline(
    tx: &mut Transaction,
    bin: &Path,
    bits: u32,
    scan: &Value,
    payload: &[Value],
    manifest: &mut Value,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    if rows(&scan["streamlineFiles"])
        .iter()
        .any(|f| text(&f["name"]).eq_ignore_ascii_case("sl.interposer.dll") && f["bitness"] == bits)
    {
        log(json!({"code":"streamlineKept","params":{}}));
        return Ok(());
    }
    for item in payload.iter().filter(|i| plugin(text(&i["name"]))) {
        let dest = child(bin, text(&item["name"]))?;
        let src = Path::new(text(&item["path"]));
        if tx.exists(&dest)
            || Pe::open(src)
                .ok()
                .flatten()
                .and_then(|p| p.bitness(false, false))
                != Some(bits)
        {
            continue;
        }
        tx.copy_tracked(
            manifest,
            src,
            &dest,
            &json!({"kind":"streamline","newVersion":item["version"]}),
        )?;
        let rel = tx.relative(&dest)?;
        if !manifest["renodxStreamline"].is_object() {
            manifest["renodxStreamline"] = json!({})
        }
        manifest["renodxStreamline"][&rel] = json!(tx.digest(&dest)?);
        log(json!({"code":"added","params":{"rel":rel,"version":item["version"]}}));
    }
    Ok(())
}

pub fn release_multipass_streamline(
    tx: &mut Transaction,
    bin: &Path,
    manifest: &mut Value,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    let known = rows(&runtime::catalog()["packs"])
        .iter()
        .filter(|p| p["id"] == "sl-baseline" || p["id"] == "sl-modern")
        .flat_map(|p| rows(&p["files"]))
        .collect::<Vec<_>>();
    for item in rows(&manifest["added"]).to_vec() {
        let rel = text(&item);
        let dest = tx.safe(rel)?;
        let Some(name) = dest
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| plugin(n))
        else {
            continue;
        };
        if !dest.parent().is_some_and(|p| key(p) == key(bin)) {
            continue;
        }
        let expected = manifest["renodxStreamline"][rel].as_str();
        let mut legacy = known.iter().filter(|f| {
            Path::new(text(&f["path"]))
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        });
        if expected.is_none() && legacy.clone().next().is_none() {
            continue;
        }
        if rows(&manifest["replaced"])
            .iter()
            .any(|row| key(Path::new(text(&row["rel"]))) == key(Path::new(rel)))
        {
            continue;
        }
        if tx.exists(&dest) {
            let hash = tx.digest(&dest)?;
            if expected.map_or_else(|| legacy.any(|f| f["sha256"] == hash), |pin| pin == hash) {
                tx.remove(&dest)?;
                log(json!({"code":"neuralModelDisabled","params":{"rel":rel}}));
            }
        }
        // A replacement installed by another tool must survive full restore.
        manifest["added"]
            .as_array_mut()
            .ok_or(JournalError::Invalid)?
            .retain(|v| key(Path::new(text(v))) != key(Path::new(rel)));
        set_installed_hash(manifest, rel, None);
    }
    manifest
        .as_object_mut()
        .ok_or(JournalError::Invalid)?
        .shift_remove("renodxStreamline");
    Ok(())
}

pub fn enable_addon_in_ini(
    tx: &mut Transaction,
    bin: &Path,
    names: &[&str],
    manifest: &mut Value,
    payload: &Path,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    let Some(first) = names.first() else {
        return Ok(());
    };
    let loc = if first.to_ascii_lowercase().ends_with(".addon32") {
        "dlss5-zh-cn.addon32"
    } else {
        "dlss5-zh-cn.addon64"
    };
    let real = !key(bin).starts_with(key(&std::env::temp_dir()).trim_end_matches('\\'));
    let localized = child(bin, loc)?;
    if !payload.as_os_str().is_empty() && tx.is_dir(bin) {
        let source = child(payload, &format!("enhanced/zh-cn/{loc}"))?;
        if source.is_file() {
            tx.copy_tracked(manifest, &source, &localized, &json!({"kind":"addon"}))?
        }
    }
    let path = child(bin, "ReShade.ini")?;
    if !tx.exists(&path) {
        return Ok(());
    }
    let before = String::from_utf8_lossy(&tx.read(&path)?).into_owned();
    let mut addons = names.to_vec();
    if tx.exists(&localized) {
        addons.push(loc)
    }
    let mut out = ini::enable_addons(&before, &addons);
    if out != before {
        log(json!({"code":"addonEnabledInIni","params":{}}))
    }
    if names
        .iter()
        .any(|name| name.eq_ignore_ascii_case("renodx-dlss5.addon64"))
    {
        let desktop = manifest["neuralRendering"]["resourceTier"] == "full"
            || matches!(
                text(&manifest["hardwareProfile"]),
                "rtx40_desktop" | "rtx50_desktop"
            );
        if !desktop {
            for section in ["RenoDX DLSS", "RenoDX.DLSS5"] {
                if ini::get(&out, section, "NRPasses")
                    .and_then(|s| s.parse::<f64>().ok())
                    .is_some_and(|n| n > 1.0)
                {
                    out = ini::set(&out, section, "NRPasses", "1");
                }
            }
        }
        if ini::get(&out, "RenoDX.DLSS5", "UiLanguage")
            .is_some_and(|s| !matches!(s, "" | "zh-Hans" | "auto"))
        {
            out = ini::set(&out, "RenoDX.DLSS5", "UiLanguage", "zh-Hans");
        }
    }
    if real {
        for section in ["OVERLAY", "RenoDX.DLSS5"] {
            if ini::get(&out, section, "UiLanguage") != Some("zh-Hans") {
                out = ini::set(&out, section, "UiLanguage", "zh-Hans")
            }
        }
    }
    if out != before {
        tx.write_tracked(manifest, &path, out.as_bytes(), &json!({"kind":"config"}))?
    }
    Ok(())
}
