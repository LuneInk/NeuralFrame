//! Deployment IPC. Only engine selections and identifiers cross the desktop
//! boundary. All paths and file permissions are resolved from local state.
mod consent;
mod overlay;
use super::*;
use crate::{components, hardware::cached_hardware, review};
use neuralframe_engine::{
    components::path_key,
    hardware,
    library::{
        api_preference, compatibility,
        details::setup_target,
        inspection::{scan_game, scan_source},
        reshade_proxy, routes,
    },
    maintenance::addons,
    review::rejected,
    runtime,
    storage::{
        apply,
        backend::{self, COMPONENT_ROUTES},
        preflight,
        registration::vulkan,
        transaction::Transaction,
    },
};

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn special(route: &str) -> bool {
    route == "encore" || COMPONENT_ROUTES.contains(&route)
}

pub(super) fn request(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    let route = text(ctx.arg(2));
    let mut request = json!({"kind":"install"});
    for (index, key) in [
        (1, "exePath"),
        (2, "requestedRoute"),
        (3, "requestedApi"),
        (5, "optiSettings"),
    ] {
        if ctx.has(index) {
            request[key] = ctx.arg(index).clone();
        }
    }
    if route == "optiscaler" {
        request["optiVersion"] = preferred(ctx, dir, true, None)?;
    }
    let mut patch = Value::Null;
    let mut config = json!({});
    if special(route) {
        let result =
            components::resolve_config(ctx, dir, &json!({"route":route,"exePath":ctx.arg(1)}))?;
        if result["ok"] != true {
            return Ok(result);
        }
        config = result["config"].clone();
        patch = result["policyPatch"].clone();
        if let Some(id) = config.get("encorePackageId") {
            request["encorePackageId"] = id.clone();
        }
        if let Some(id) = config["graphics"].get("mfgPackageId") {
            request["mfgPackageId"] = id.clone();
        }
    }
    review::managed(ctx, dir, &request, ctx.arg(4), &patch, |_, tx| {
        run(ctx, dir, &request, &config, tx)
    })
}

fn chosen(
    ctx: &Context<'_>,
    dir: &Path,
    plan: &Value,
    state: &Value,
) -> Result<(Value, Value, String)> {
    let path = plan["exePath"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(Path::new);
    let scan = scan_game(dir, path);
    let detected = if let Some(path) = path {
        rows(&scan["exeCandidates"]).iter().find(|row|path.is_absolute()&&path_key(path)==path_key(Path::new(text(&row["path"]))))
          .ok_or_else(||rejected("errSelectedExeMissing",ctx.text("所选游戏程序已不在扫描列表中，请刷新后重新选择。","The selected executable is no longer in the scan. Refresh and select it again.")))?
    } else {
        &scan["chosen"]
    };
    let exe = detected["path"].as_str().map(Path::new).ok_or_else(|| {
        rejected(
            "errNoExe",
            ctx.text("未找到游戏主程序。", "No game executable found."),
        )
    })?;
    let api = plan["requestedApi"]
        .as_str()
        .unwrap_or_else(|| api_preference(state, dir, exe));
    let target = setup_target(dir, &scan, detected, api);
    if let Some(code) = compatibility::target_issue(dir, Some(exe)) {
        return Err(rejected(code, code));
    }
    if target["launcherProtected"] == true {
        return Err(rejected("errWutheringWaves",ctx.text("鸣潮使用独立加载器，请在游戏页的画质与补帧面板预览应用。","Wuthering Waves uses its standalone loader. Preview the change in the game’s Graphics and Frame Generation panel.")));
    }
    Ok((scan, target, api.to_owned()))
}

fn select_route(
    ctx: &Context<'_>,
    dir: &Path,
    plan: &Value,
    scan: &Value,
    target: &mut Value,
) -> Result<String> {
    let requested = text(&plan["requestedRoute"]);
    if matches!(
        requested,
        "encore" | "xemfg" | "xemfg-optiscaler" | "optifg" | "mfg-scene-feed"
    ) {
        let exe = Path::new(text(&target["path"]));
        target["antiCheatWarning"] = json!(compatibility::has_anti_cheat(dir, Some(exe)));
        let issue = if requested == "encore" {
            routes::encore_reason(target)
        } else {
            routes::graphics_route_reason(requested, target)
        };
        if let Some(reason) = issue {
            return Err(rejected("errSelectedRouteUnavailable", reason));
        }
    }
    let available = routes::setup_routes(target);
    if !requested.is_empty() && !available.contains(&requested) {
        if requested == "optiscaler" {
            let code = routes::opti_reason(target).unwrap_or("optiUnsupported");
            return Err(rejected(code, review::feature(ctx, code)));
        }
        return Err(rejected("errSelectedRouteUnavailable",ctx.text("所选安装路线已不适用于当前游戏程序和图形 API。请刷新游戏详情，重新选择安装路线。","The selected install route is unavailable for this executable and graphics API. Refresh the game details and select a route again.")));
    }
    if available.is_empty() {
        return Err(rejected(
            "unsupportedRendererHint",
            "This rendering API is not supported. Select the game’s DirectX 11 mode where available.",
        ));
    }
    if !requested.is_empty() {
        return Ok(requested.to_owned());
    }
    let recommended = routes::recommendation(scan, target);
    Ok(recommended["route"]
        .as_str()
        .unwrap_or(available[0])
        .to_owned())
}

fn release(ctx: &Context<'_>, dir: &Path, route: &str, plan: &Value) -> Result<Value> {
    let release = if route == "optiscaler" {
        let version = if let Some(s) = plan["optiVersion"].as_str() {
            json!(s)
        } else {
            preferred(ctx, dir, true, None)?
        };
        optiscaler::checked_release(&ctx.backend.profile, text(&version))?
    } else {
        Value::Null
    };
    if let Some(settings) = plan.get("optiSettings")
        && !optiscaler::valid_change(settings, text(&release["version"]))
    {
        return Err(rejected(
            "errOptiSettings",
            ctx.text(
                "OptiScaler 构建或参数已变化，请刷新后重新预览。",
                "Refresh and preview the current OptiScaler build and settings.",
            ),
        ));
    }
    Ok(release)
}

fn opti_source(
    ctx: &Context<'_>,
    tx: &Transaction,
    target: &Value,
    release: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let exe = Path::new(text(&target["path"]));
    let bin = exe
        .parent()
        .ok_or_else(|| rejected("errNoExe", "未找到游戏主程序。"))?;
    if target["api"] == "vulkan"
        && vulkan::existing(|file| path_key(file).contains("reshade")).is_some()
    {
        return Err(rejected("errOptiVulkanLayer", "errOptiVulkanLayer"));
    }
    consent::prerequisite(
        ctx,
        tx,
        64,
        bin,
        "OptiScaler",
        &["msvcp140_atomic_wait.dll"],
    )?;
    log(json!({"code":"optiDownloading","params":{}}));
    let version = text(&release["version"]);
    let root = neuralframe_engine::components::safe(
        &ctx.backend.profile,
        &format!("components/OptiScaler-{version}"),
    )?;
    if !optiscaler::verify_cache(&root, release, "cache")? {
        return Err(runtime::Missing::new(
            vec![format!("optiscaler:{version}")],
            vec![json!({"name":format!("OptiScaler {version}"),"size":release["size"]})],
        )
        .into());
    }
    log(json!({"code":"optiVerified","params":{"version":version}}));
    Ok(json!(root))
}

fn run(
    ctx: &Context<'_>,
    dir: &Path,
    plan: &Value,
    engine: &Value,
    tx: &mut Transaction,
) -> Result<Value> {
    let state = ctx.backend.snapshot();
    let (scan, mut target, selection) = chosen(ctx, dir, plan, &state)?;
    let route = select_route(ctx, dir, plan, &scan, &mut target)?;
    let route = route.as_str();
    let api = text(&target["api"]);
    let exe = Path::new(text(&target["path"]));
    let bin = exe
        .parent()
        .ok_or_else(|| rejected("errNoExe", "未找到游戏主程序。"))?;
    let bits = target["bitness"].as_u64().unwrap_or(64) as u32;
    tx.relative(exe)?;
    tx.install_target = json!({"route":route,"exe":exe,"bitness":bits});
    tx.observed_target_exe = Some(exe.to_owned());
    if matches!(route, "native" | "renodx" | "feeder" | "optiscaler") {
        let hardware = cached_hardware(false);
        tx.install_target["gpu"] = hardware["gpu"].clone();
        if hardware["gpu"]["nvidiaPresent"] == false {
            return Err(rejected("errNeuralGpuUnsupported",ctx.text("此安装方式需要 NVIDIA 显卡运行 DLSS 神经渲染。已检测到的显示适配器均非 NVIDIA。","This route uses NVIDIA DLSS neural rendering. All detected display adapters are from other vendors.")));
        }
    }
    let release = release(ctx, dir, route, plan)?;
    let preview = tx.preview();
    let mut log = |mut event: Value| {
        if !preview {
            event["dir"] = json!(dir);
            ctx.emit("job", event);
        }
    };
    if !preview {
        preflight::assert_game_closed(dir, Some(exe))?;
    }
    if special(route) {
        let accepted = consent::inspect(ctx, tx, &target, route, None)?;
        let mut options = engine.clone();
        options["route"] = json!(route);
        options["exePath"] = json!(exe);
        options["apiOverride"] = json!(selection);
        return super::combined_with_consent(ctx, tx, &options, Some(accepted));
    }

    let optional_model = release["optionalModel"] == true;
    if !optional_model {
        components::require_runtime(
            ctx,
            &json!({"kind":"install","route":route,"target":target,"scan":scan}),
        )?;
    }
    let payload = components::payload(ctx);
    let mut source = scan_source(&payload);
    if source["ok"] != true {
        if !optional_model {
            return Err(rejected(
                "errNoNeuralRuntime",
                "缺少运行库，请先准备所需组件。",
            ));
        }
        source = json!({"payload":[]});
    }
    let old = tx.active_manifest()?.unwrap_or_default();
    let same = old["game"]["api"] == api
        && old["game"]["exe"]
            .as_str()
            .is_some_and(|s| path_key(&dir.join(s)) == path_key(exe));
    let changed = old.is_object() && (old["route"] != route || !same);
    if changed
        && !(same && old["route"] == "hud")
        && (api == "vulkan" || old["game"]["api"] == "vulkan")
    {
        return Err(rejected("errBackendVulkanSwitch", "errBackendVulkanSwitch"));
    }
    let settings_only = route == "optiscaler"
        && plan["optiSettings"].is_object()
        && same
        && old["route"] == route
        && old["optiscaler"]["version"] == release["version"]
        && old["game"]["apiLabel"] == target["apiLabel"];
    let version = if settings_only {
        None
    } else {
        release["version"].as_str()
    };
    let accepted = consent::inspect(ctx, tx, &target, route, version)?;
    if accepted {
        log(json!({"code":"antiCheatRiskAccepted","params":{}}));
    }
    if !preview && matches!(route, "native" | "feeder") {
        let warning = hardware::driver_neural_fault(&Value::Null);
        if warning["fault"] == true {
            log(json!({"code":"driverNeuralFault","params":{"gpu":warning["names"]}}));
        }
    }
    let mut options = json!({"gameDir":dir,"target":target,"exePath":exe,"api":api,"apiLabel":target["apiLabel"],"bitness":bits,"route":route,
        "antiCheatAcknowledged":accepted,"emulator":target["emulator"],"payloadDir":payload,"userDataDir":ctx.backend.profile,
        "resources":ctx.backend.resources,"optiVersion":release["version"],"optiSettings":plan["optiSettings"],"optiSettingsOnly":settings_only,
        "reshadeSetup":apply::reshade_setup(&payload),"installReShade":true,"addMissingDlss":true,"addStreamline":false,"upgradeReShade":false});
    if settings_only {
        tx.settings_only = true;
        return backend::install(tx, &scan, &options, &mut log);
    }
    if route == "optiscaler" {
        optiscaler::check_conflicts(tx, exe, &old, api, &release)?;
        options["optiRoot"] = opti_source(ctx, tx, &target, &release, &mut log)?;
    }
    if route == "feeder" {
        ensure!(
            source["feeder"][if bits == 32 { "ok32" } else { "ok64" }] == true,
            "Feeder payload is incomplete or from mixed releases. Reinstall the updated NeuralFrame package."
        );
        consent::prerequisite(ctx, tx, bits, bin, "Feeder", &[])?;
        if bits == 32 {
            consent::prerequisite(ctx, tx, 64, &bin.join("host64"), "Feeder", &[])?;
        }
        options["runtimeStack"] = json!("oct2026-310.9.16");
        apply::prepare_feeder(tx, &options, &mut source, &mut log)?;
    }
    if let Some(addon) = source["addon"].as_str().map(Path::new)
        && let Some(path) = addons::replacement(&state, addon)
    {
        source["addon"] = json!(path);
    }
    if route == "native" && bits == 64 {
        options["companions"] = json!(addons::companions(
            &state,
            Path::new(text(&source["addon"]))
        ));
    }
    options["source"] = source;
    let proxy = if matches!(api, "dxgi" | "d3d8" | "d3d9" | "ddraw")
        && target["apiLabel"] != "DirectX 12"
        && route != "optiscaler"
    {
        reshade_proxy(&state, dir, exe)
    } else {
        "dxgi"
    };
    options["reshadeProxy"] = json!(proxy);
    let overlay = overlay::plan(ctx, &target, route, &mut log);
    if !preview {
        preflight::assert_game_closed(dir, Some(exe))?;
    }
    let mut manifest = backend::install(tx, &scan, &options, &mut log)?;
    if let Some(plan) = overlay {
        overlay::attach(ctx, tx, &target, &mut manifest, &plan, &mut log)?;
    }
    Ok(
        json!({"ok":true,"replaced":rows(&manifest["replaced"]).len(),"added":rows(&manifest["added"]).len()}),
    )
}
