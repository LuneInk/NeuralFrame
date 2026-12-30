//! Route changes restore the old file set and publish the new one under a
//! single journal. Shared registrations leave only after the receipt is safe.
use super::*;
use crate::{
    hardware::enhanced,
    library::{compatibility, inspection::targets::installed_proxy},
    review::rejected,
    storage::{
        apply, preflight,
        registration::{self, delta, miles},
        restore,
        transaction::{CHECKPOINT, MANIFEST},
    },
};

fn matches_target(root: &Path, manifest: &Value, config: &Value) -> bool {
    let game = &manifest["game"];
    game["api"] == config["api"]
        && game["exe"]
            .as_str()
            .is_some_and(|rel| key(&root.join(rel)) == key(Path::new(text(&config["exePath"]))))
}
fn changed_proxy(manifest: &Value, config: &Value) -> bool {
    let api = text(&config["api"]);
    let wrapped = config["route"] == "feeder" && matches!(api, "ddraw" | "d3d8" | "d3d9");
    (api == "dxgi" || wrapped)
        && installed_proxy(manifest).is_some_and(|slot| {
            format!("{slot}.dll") != apply::hook_for_api("dxgi", text(&config["reshadeProxy"]))
        })
}
fn changed_layout(manifest: &Value, config: &Value) -> bool {
    let old = text(&manifest["optiscaler"]["version"]);
    let new = text(&config["optiVersion"]);
    config["route"] == "optiscaler"
        && !old.is_empty()
        && !new.is_empty()
        && old != new
        && [old, new]
            .iter()
            .any(|v| optiscaler::release_for(v)["layout"]["streamline"] == true)
}
fn writable(tx: &Transaction, exe: &Path, config: &Value) -> Result<()> {
    tx.relative(exe)?;
    if let Some(code) = compatibility::target_issue(tx.root(), Some(exe)) {
        return Err(rejected(code, code));
    }
    if !preflight::can_write(tx, tx.root()) {
        return Err(rejected("errNoWriteAccess", "errNoWriteAccess"));
    }
    if compatibility::has_anti_cheat(tx.root(), Some(exe))
        && config["antiCheatAcknowledged"] != true
    {
        return Err(rejected("errAntiCheatConsent", "errAntiCheatConsent"));
    }
    if tx.exists(&tx.safe(CHECKPOINT)?) {
        return Err(rejected("errBackendRecovery", "errBackendRecovery"));
    }
    Ok(())
}

fn configure_monitor(
    tx: &mut Transaction,
    scan: &Value,
    config: &Value,
    active: Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    if let Some(mode) = config.get("monitorMode") {
        ensure!(
            mode.as_u64().is_some_and(|m| m <= 2),
            "无效的性能监控显示模式。"
        );
    }
    if let Some(corner) = config.get("monitorCorner") {
        ensure!(
            corner.as_u64().is_some_and(|m| m <= 3),
            "无效的监控浮窗位置。"
        );
    }
    ensure!(
        !active.is_object() || matches_target(tx.root(), &active, config),
        "请为当前已部署的游戏程序和渲染 API 配置性能监控。"
    );
    let mut options = config.clone();
    options["route"] = json!("hud");
    if options["monitorSettingsOnly"] != true
        && crate::library::details::inspect_performance_monitor(
            tx.root(),
            &options["target"],
            &active,
        )["installed"]
            != true
    {
        let lib = components::Library::new(
            Path::new(text(&options["userDataDir"])),
            Path::new(text(&options["resources"])),
        );
        runtime::Cache::new(&lib).require(&json!({"kind":"enhanced","route":"hud"}))?;
    }
    options["activeManifest"] = active;
    enhanced::install_optional(tx, scan, &mut Value::Null, &options, log)
}

fn monitor_settings(tx: &Transaction, exe: &Path) -> Result<(u8, u8)> {
    let file = child(exe.parent().ok_or(JournalError::Unsafe)?, "ReShade.ini")?;
    let body = if tx.exists(&file) {
        ini::decode(&tx.read(&file)?)
    } else {
        String::new()
    };
    let read = |field: &str, limit: u8, default: u8| {
        ini::get(&body, "DLSS5Swapper.HUD", field)
            .filter(|v| v.len() == 1)
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|n| *n <= limit)
            .unwrap_or(default)
    };
    Ok((read("Mode", 2, 0), read("Corner", 3, 1)))
}

fn release_previous(
    tx: &mut Transaction,
    old: &Value,
    config: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    let profile = Path::new(text(&config["userDataDir"]));
    log(json!({"code":"backendSwitching","params":{"from":old["route"],"to":config["route"]}}));
    save_profile(tx, old)?;
    let registry = registration::checked_registry(profile, tx.root(), old)?.is_some();
    restore::restore_files(tx, old, &Default::default(), log)?;
    tx.remove(&tx.safe(MANIFEST)?)?;
    if registry {
        if tx.preview() {
            registration::detach_registry(tx, profile, old)?;
        } else {
            let previous = old.clone();
            let profile = profile.to_owned();
            tx.defer_action("legacy-registry", Some("legacy-registry"), move |tx| {
                registration::detach_registry(tx, &profile, &previous)
                    .map_err(registration::into_journal)
            })?;
        }
    }
    if old["route"] == "sm86-delta" && old["graphicsRoute"]["deltaCache"]["owned"] == true {
        if tx.preview() {
            delta::detach(tx, old, false)?;
        } else {
            let previous = old.clone();
            tx.defer_action("detach-delta", Some("delta-cache"), move |tx| {
                delta::detach(tx, &previous, false).map_err(registration::into_journal)
            })?;
        }
    }
    if miles::needs_detach(tx.root(), old) {
        if tx.preview() {
            miles::detach(tx)?;
        } else {
            tx.defer_action("miles-driver-profile", None, |tx| {
                miles::detach(tx).map_err(registration::into_journal)
            })?;
        }
    }
    Ok(())
}

fn restore_profile(
    tx: &mut Transaction,
    exe: &Path,
    api: &str,
    route: &str,
    profile: &Value,
) -> Result<()> {
    let Some(files) = profile.as_object().filter(|obj| !obj.is_empty()) else {
        return Ok(());
    };
    let mut manifest = tx.begin_manifest(exe, api, false)?;
    manifest["route"] = json!(route);
    for (rel, content) in files {
        let dest = tx.safe(rel)?;
        tx.write_tracked(
            &mut manifest,
            &dest,
            text(content).as_bytes(),
            &json!({"kind":"config"}),
        )?;
    }
    tx.save_manifest(&manifest)?;
    Ok(())
}

pub fn install(
    tx: &mut Transaction,
    scan: &Value,
    config: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let exe = Path::new(text(&config["exePath"]));
    let api = text(&config["api"]);
    let route = text(&config["route"]);
    writable(tx, exe, config)?;
    if route == "optiscaler" && config["optiSettingsOnly"] == true {
        return optiscaler::update(tx, config);
    }
    let mut old = tx.active_manifest()?.unwrap_or_default();
    if route == "hud" {
        return configure_monitor(tx, scan, config, old, log);
    }
    let same = matches_target(tx.root(), &old, config);
    let keep_opti = same && old["route"] == "optiscaler" && matches!(route, "anr-addon" | "optifg");
    let keep_hook = same
        && api == "dxgi"
        && route == "anr"
        && matches!(text(&old["route"]), "native" | "renodx")
        && old["mfg"]["enabled"] != true
        && matches!(text(&old["mfg"]["mode"]), "" | "off");
    let reuse_layer = same && old["route"] == "hud" && api == "vulkan";
    let changed = old.is_object()
        && !reuse_layer
        && !keep_hook
        && !keep_opti
        && (old["route"] != route
            || !same
            || changed_layout(&old, config)
            || changed_proxy(&old, config));
    let retain_monitor = same && (old["route"] == "hud" || old["performanceMonitor"].is_object());
    let monitor = if retain_monitor && changed {
        Some(monitor_settings(tx, exe)?)
    } else {
        None
    };
    if changed
        && !(same && old["route"] == "optiscaler" && config["route"] == old["route"])
        && (old["game"]["api"] == "vulkan" || api == "vulkan")
    {
        return Err(rejected("errBackendVulkanSwitch", "errBackendVulkanSwitch"));
    }
    if reuse_layer {
        enhanced::assert_owned_files(tx, &old)?;
        old["performanceMonitor"] = old["graphicsRoute"].take();
        let obj = old.as_object_mut().unwrap();
        obj.shift_remove("graphicsRoute");
        obj.shift_remove("route");
        tx.save_manifest(&old)?;
    }
    let optional = COMPONENT_ROUTES.contains(&route);
    let classic = matches!(route, "native" | "feeder" | "renodx");
    if old.is_null() && classic && !(api == "vulkan" && route == "feeder") {
        let mut initial = tx.begin_manifest(exe, api, false)?;
        for file in config_paths(tx, exe, route)? {
            if tx.exists(&file) {
                tx.track_before_write(&mut initial, &file, &json!({"kind":"config"}), None)?;
            }
        }
        tx.save_manifest(&initial)?;
    }
    if changed {
        release_previous(tx, &old, config, log)?;
    }
    if classic {
        apply::assert_loader_compatible(tx, config, if changed { &Value::Null } else { &old })?;
    }
    let profile = if changed || old.is_null() {
        load_profile(tx, exe, api, route)?
    } else {
        json!({})
    };
    if classic {
        restore_profile(tx, exe, api, route, &profile)?;
    }
    let mut options = config.clone();
    options["profile"] = profile;
    let mut manifest = if optional {
        options["keepOptiHost"] = json!(keep_opti);
        enhanced::install_optional(tx, scan, &mut Value::Null, &options, log)?
    } else {
        match route {
            "native" | "renodx" => apply::install_native(tx, scan, &options, log)?,
            "feeder" => apply::install_feeder(tx, &options, log)?,
            "optiscaler" => optiscaler::install(tx, &options, log)?,
            "encore" => crate::storage::encore::install(tx, scan, &options, log)?,
            _ => return Err(rejected("errRouteInvalid", "无法识别此安装方式。")),
        }
    };
    if route == "optiscaler" && matches!(text(&old["route"]), "feeder" | "native" | "renodx") {
        manifest["previousReShadeRoute"] = old["route"].clone();
    }
    tx.save_manifest(&manifest)?;
    if let Some((mode, corner)) = monitor {
        options["graphics"] = json!({});
        options["monitorMode"] = json!(mode);
        options["monitorCorner"] = json!(corner);
        if options["payloadDir"].is_null() {
            options["payloadDir"] = options["source"]["payloadRoot"].clone();
        }
        manifest = configure_monitor(tx, scan, &options, manifest, log)?;
    }
    Ok(manifest)
}
