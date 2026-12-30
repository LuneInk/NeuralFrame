use super::*;
use neuralframe_engine::maintenance::overlay;

pub(super) fn plan(
    ctx: &Context<'_>,
    target: &Value,
    route: &str,
    log: &mut dyn FnMut(Value),
) -> Option<Value> {
    let profile = &ctx.backend.profile;
    let settings =
        crate::overlay::preferences::read(&profile.join("overlay-preferences.json"), false).ok()?;
    if settings["enabled"] != true {
        return None;
    }
    if target["bitness"] != 64
        || target["api"] != "dxgi"
        || target["apiLabel"] == "DirectX 10"
        || !matches!(route, "native" | "feeder")
    {
        let why = if target["bitness"] != 64 {
            "bits"
        } else if route == "renodx" {
            "multipass"
        } else if route == "optiscaler" {
            "optiscaler"
        } else {
            "api"
        };
        log(
            json!({"code":"overlayNotForRoute","params":{"why":why,"api":target["apiLabel"].as_str().unwrap_or_else(||text(&target["api"]))}}),
        );
        return None;
    }
    let builtin = ctx
        .backend
        .resources
        .join("overlay/dlss5-lab-overlay.addon64");
    match overlay::prepare(profile, &builtin, target, route) {
        Ok(value) => Some(value),
        Err(error) => {
            log(json!({"code":"overlaySkipped","params":{"error":error.to_string()}}));
            None
        }
    }
}
pub(super) fn attach(
    ctx: &Context<'_>,
    tx: &mut Transaction,
    target: &Value,
    manifest: &mut Value,
    plan: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    if manifest["route"] == "feeder" {
        let file = Path::new(text(&target["path"])).with_file_name("dlss5-feed.cfg");
        if tx.exists(&file) {
            let content =
                overlay::complete_feeder_config(&String::from_utf8_lossy(&tx.read(&file)?));
            tx.write_tracked(
                manifest,
                &file,
                content.as_bytes(),
                &json!({"kind":"config"}),
            )?;
        }
    }
    overlay::attach(tx, &ctx.backend.profile, target, manifest, plan)?;
    log(json!({"code":"addonInstalled","params":{"name":"DLSS 5 Overlay (F8)"}}));
    Ok(())
}
