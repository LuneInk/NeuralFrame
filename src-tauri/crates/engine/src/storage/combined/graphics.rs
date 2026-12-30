//! Preserve choices recorded for this exact route and executable. A new
//! installation should not inherit package IDs from a different game binary.
use super::*;
use crate::storage::backend;

pub(super) fn apply(
    tx: &mut Transaction,
    scan: &Value,
    options: &mut Value,
    existing: &Value,
    protected: bool,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    if options.get("performanceMonitor").is_some() || options["route"] == "hud" {
        let monitor = options["performanceMonitor"].clone();
        let install = monitor["install"] == true;
        let settings = !install && (monitor.is_object() || monitor.is_array());
        ensure!(
            !settings
                || (!monitor.is_array()
                    && (monitor.get("mode").is_some() || monitor.get("corner").is_some())),
            "请选择监控显示模式或浮窗位置。"
        );
        options["route"] = json!("hud");
        options["monitorSettingsOnly"] = json!(settings);
        if install || settings {
            if let Some(mode) = monitor.get("mode") {
                options["monitorMode"] = mode.clone();
            }
        } else if options.get("performanceMonitor").is_some() {
            options["monitorMode"] = monitor.clone();
        }
        if let Some(corner) = monitor.get("corner") {
            options["monitorCorner"] = corner.clone();
        }
        enhanced::optional::validate_target(tx.root(), scan, options)?;
    } else {
        ensure!(!protected, "鸣潮使用独立加载路线。");
        let route = text(&options["route"]).to_owned();
        let same = existing["route"] == route
            && !text(&existing["game"]["exe"]).is_empty()
            && target_matches(tx.root(), scan, existing);
        let prior = if same { existing } else { &Value::Null };
        let mut graphics = json!({});
        if same && route.starts_with("sm86") {
            graphics["buildId"] =
                json!(prior["graphicsRoute"]["buildId"].as_str().unwrap_or(&route));
        }
        for id in ["intelPackageId", "mfgPackageId"] {
            if !text(&prior["graphicsRoute"][id]).is_empty() {
                graphics[id] = prior["graphicsRoute"][id].clone();
            }
        }
        for (key, val) in options["graphics"].as_object().into_iter().flatten() {
            graphics[key] = val.clone();
        }
        if route == "sm86" {
            enhanced::optional::assert_sm86_selection(
                text(&graphics["buildId"]),
                prior,
                Path::new(text(&options["userDataDir"])),
            )?;
        }
        options["graphics"] = graphics;
        enhanced::optional::validate_target(tx.root(), scan, options)?;
        let request = json!({"kind":"enhanced","route":route,"config":{"graphics":options["graphics"],"gpuName":options["gpuName"],
            "nvidiaPresent":options["nvidiaPresent"],"runtimeStack":options["runtimeStack"],"userDataDir":options["userDataDir"]}});
        resources::prepare(
            tx,
            scan,
            options,
            request,
            route == "anr" && options["graphics"]["neural"] == true,
            !same || prior["game"]["api"] != options["api"],
        )?;
    }
    backend::install(tx, scan, options, log)?;
    Ok(json!({"ok":true,"restartRequired":true}))
}
