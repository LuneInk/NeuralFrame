//! Native and multipass consumers. A disabled multipass plug-in may only
//! be reinstated from the verified original recorded on this game.
use super::*;
use crate::{
    library::version::Version,
    pe::Pe,
    storage::{apply, transaction::original_path},
};

fn has_consumer(tx: &Transaction, file: &Path, name: &str) -> bool {
    tx.effective(file)
        .and_then(|f| Pe::open(&f).ok().flatten())
        .is_some_and(|mut pe| {
            pe.bitness(true, false) == Some(64)
                && pe.has_exports(&["NAME".into(), "DESCRIPTION".into()], Some(name))
        })
}
pub(super) fn install(
    tx: &mut Transaction,
    scan: &Value,
    config: &Value,
    manifest: &mut Value,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    let dir = Path::new(text(&config["exePath"]))
        .parent()
        .ok_or(JournalError::Unsafe)?;
    let payload = Path::new(text(&config["payloadDir"]));
    let multipass = manifest["route"] == "renodx";
    set_profile(manifest, config);
    apply::retire_old_shader_compiler(tx, manifest, dir, log)?;
    let rival = "renodx-dlss.addon64";
    let name = if multipass {
        rival
    } else {
        "renodx-dlss5.addon64"
    };
    let dest = dir.join(name);
    let rel = tx.relative(&dest)?;
    let tracked = rows(&manifest["replaced"])
        .iter()
        .find(|r| text(&r["rel"]).eq_ignore_ascii_case(&rel));
    let saved =
        tracked.filter(|r| multipass && !tx.exists(&dest) && r["kind"] == "disabled-component");
    let source = if let Some(row) = saved {
        let original = original_path(tx.root(), manifest, text(&row["rel"]))?;
        crate::storage::restore::checked_original_hash(tx, manifest, row)?;
        original
    } else if multipass {
        payload.join("feeder/host64").join(name)
    } else {
        payload.join(name)
    };
    let installed = has_consumer(tx, &dest, name);
    let alternative = (!multipass && has_consumer(tx, &dir.join(rival), rival))
        || scan["install"]["optiscaler"]["installed"] == true;
    let managed = tracked.is_some()
        || rows(&manifest["added"])
            .iter()
            .any(|v| text(v).eq_ignore_ascii_case(&rel));
    let replace = !multipass
        && installed
        && tx.exists(&source)
        && (tx
            .effective(&dest)
            .and_then(|p| p.metadata().ok())
            .map(|m| m.len())
            != tx
                .effective(&source)
                .and_then(|p| p.metadata().ok())
                .map(|m| m.len())
            || (managed && tx.digest(&dest)? != tx.digest(&source)?));
    if (!installed && !alternative) || replace {
        if !has_consumer(tx, &source, name) {
            return Err(rejected(
                "errNoNeuralRuntime",
                format!("缺少神经渲染插件或文件身份不匹配：{name}"),
            ));
        }
        apply::set_aside_rivals(tx, manifest, dir, name, log)?;
        let actual = tx.effective(&source).ok_or(JournalError::Unsafe)?;
        tx.copy_tracked(
            manifest,
            &source,
            &dest,
            &json!({"kind":"addon","newVersion":Version::open(&actual).number()}),
        )?;
    }
    if tx.exists(&dest) {
        apply::enable_addon_in_ini(tx, dir, &[name], manifest, payload, log)?;
    }
    let sr = if config["runtimeStack"] == "oct2026-310.9.16" {
        "enhanced/streamline-2.14.16/nvngx_dlss.dll"
    } else {
        "streamline/nvngx_dlss.dll"
    };
    let source = payload.join(sr);
    let dest = dir.join("nvngx_dlss.dll");
    if source.is_file() && !tx.exists(&dest) {
        tx.copy_tracked(
            manifest,
            &source,
            &dest,
            &json!({"kind":"runtime","newVersion":Version::open(&source).number()}),
        )?;
    }
    enhanced::prepare_reshade_host(tx, &scan["chosen"], manifest, config, log)?;
    if text(&manifest["route"]).is_empty() {
        manifest["route"] = json!("native");
    }
    tx.save_manifest(manifest)?;
    Ok(())
}

pub(super) fn ensure_mfg_host(
    tx: &mut Transaction,
    manifest: &mut Value,
    config: &Value,
) -> Result<()> {
    let dir = Path::new(text(&config["exePath"]))
        .parent()
        .ok_or(JournalError::Unsafe)?;
    let file = dir.join("ReShade.ini");
    let addon = "renodx-mfgunlock.addon64";
    if manifest["mfg"]["backend"] != "renodx-mfgunlock"
        || !tx.exists(&file)
        || !tx.exists(&dir.join(addon))
    {
        return Ok(());
    }
    set_profile(manifest, config);
    use enhanced::ini;
    let current = ini::decode(&tx.read(&file)?);
    let text = ini::set(&current, "ADDON", "AddonPath", ".\\");
    let text = ini::set_early_addon(&text, addon, true);
    let text = ini::set(&text, "RenoDX.MFGUnlock", "RuntimeSelectionMode", "1");
    tx.write_tracked(manifest, &file, text.as_bytes(), &json!({"kind":"config"}))?;
    tx.save_manifest(manifest)?;
    Ok(())
}
