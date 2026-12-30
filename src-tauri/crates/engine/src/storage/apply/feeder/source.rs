use super::*;

/// Only a verified optional dependency can select the Lumenite path. If it
/// was absent at review, preserve that exact path even after a cache update.
pub fn prepare_feeder(
    tx: &mut Transaction,
    config: &Value,
    source: &mut Value,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    let profile = Path::new(text(&config["userDataDir"]));
    let payload = Path::new(text(&config["payloadDir"]));
    let api = text(&config["api"]);
    let feeder = &mut source["feeder"];
    ensure!(feeder.is_object(), fail("errFeederSupportMissing"));
    if matches!(api, "ddraw" | "d3d8" | "d3d9") {
        feeder["dgVoodooDir"] = json!(ensure_dg_voodoo(tx, profile, payload)?);
        log(json!({"code":"legacyWrapperReady","params":{"api":api,"bitness":config["bitness"]}}));
    }
    match ensure_lumenite(tx, profile, true) {
        Ok(root) => {
            feeder["lumeniteRoot"] = json!(root);
            log(
                json!({"code":"motionProviderReady","params":{"provider":if root.is_some(){"LumeniteFX Kernel 2.0"}else{"vort_Motion"}}}),
            );
        }
        Err(error)
            if error
                .downcast_ref::<JournalError>()
                .is_some_and(|e| e.code() == "errPreviewChanged") =>
        {
            return Err(error);
        }
        Err(error) => {
            tx.optional_fallback("lumenite", false)?;
            feeder["lumeniteRoot"] = Value::Null;
            log(json!({"code":"motionProviderFallback","params":{"error":error.to_string()}}));
        }
    }
    if config["runtimeStack"] == "oct2026-310.9.16" {
        let dir = payload.join("enhanced/feeder-1.19.0");
        for (field, rel) in [
            ("addon32", "dlss5-feed.addon32"),
            ("addon64", "dlss5-feed.addon64"),
            ("host64", "host64/dlss5-feed-host64.exe"),
            ("feedShader", "reshade-shaders/Shaders/DLSS5_Feed.fx"),
        ] {
            let path = child(&dir, rel)?;
            if path.is_file() {
                feeder[field] = json!(path);
                if field == "addon64" {
                    feeder["version"] = json!("1.19.0");
                }
            }
        }
    }
    Ok(())
}

pub fn reshade_setup(payload: &Path) -> Option<PathBuf> {
    std::fs::read_dir(payload)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|path| {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            name.starts_with("reshade_setup_") && name.ends_with("_addon.exe") && path.is_file()
        })
        .min()
}
