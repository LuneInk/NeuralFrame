//! The picker and installation both resolve symbolic choices from the same
//! catalog. A cached ID alone never creates a second, unverified download URL.
use super::*;
use crate::{deployment, hardware, review};
use neuralframe_engine::{
    library::{moves::assert_move_complete, read_preference},
    runtime,
    storage::{optiscaler, transaction::Transaction, wuwa},
};
use resolution::{resolve_engine, resolve_replaceable};

pub(super) fn symbolic(s: &str) -> bool {
    s == "__latest__" || s.starts_with("candidate:") || s.starts_with("pack:")
}
pub(super) fn engine(s: &str) -> bool {
    matches!(s, "encore" | "mfg-universal")
}
pub(super) fn catalog(ctx: &Context<'_>, dir: Option<&Path>, engines: bool) -> Result<Value> {
    let warnings = initialize(ctx)?;
    let lib = library(ctx);
    let checks = patches::Index::read(&lib.profile);
    let packages = lib.packages(&checks)?;
    let updates = updates::status(&lib, &packages, &checks, engines)?;
    let packs = runtime::Cache::new(&lib).list(&packages)?;
    let profile = dir.map(|d| lib.game_profile(d)).transpose()?;
    Ok(
        json!({"ok":true,"root":lib.root,"definitions":definitions(),"packages":packages,"warnings":warnings,
        "profile":profile,"updates":updates,"runtimePacks":packs}),
    )
}
pub(super) fn read(ctx: &Context<'_>) -> Result<Value> {
    let directory = ctx.arg(0);
    let dir = directory.as_str().filter(|n| !n.is_empty()).map(Path::new);
    if (!directory.is_null() && !directory.is_string())
        || (ctx.has(1)
            && (dir.is_some() || !matches!(ctx.arg(1).as_str(), Some("catalog" | "engines"))))
    {
        return Ok(json!({"ok":false,"code":"errComponentLibrary","message":"组件读取方式无效"}));
    }
    let initialized = ctx
        .app
        .state::<State>()
        .initialized
        .lock()
        .unwrap()
        .is_some();
    let _wait = (dir.is_some() || !initialized)
        .then(|| ctx.backend.wait_for_writes())
        .transpose()?;
    if let Some(dir) = dir {
        ctx.backend.read(|state| assert_move_complete(state, dir))?;
    }
    let mut result = catalog(ctx, dir, ctx.arg(1) == "engines")?;
    if let Some(dir) = dir {
        let pref = ctx.backend.read(|state| {
            read_preference(&state["optiscalerVersion"], dir, None)
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        let data = &mut result["profile"];
        data["policies"] =
            normalize_policies(&data["policies"], &data["selected"], pref.as_deref());
        result["optiscalerBuilds"] = deployment::list_opti_policy_builds(ctx);
        result["defaultOptiVersion"] = optiscaler::releases()[0]["version"].clone();
        result["inventory"] = review::inventory(ctx, dir)?;
        let manifest = Transaction::begin_restore(dir, true)?
            .active_manifest()?
            .unwrap_or_default();
        result["rollback"] = manifest["componentHistory"]
            .as_array()
            .and_then(|v| v.last())
            .cloned()
            .unwrap_or_default();
    }
    if dir.is_none() && !ctx.has(1) {
        result["cache"] = cache::info(
            &library(ctx),
            &cache_context(ctx, false)?,
            result["packages"].as_array().unwrap(),
            &Default::default(),
        )?;
    }
    Ok(result)
}
pub(super) fn resolved_policy(resolved: &Value) -> Value {
    match resolved["mode"].as_str() {
        Some("latest") => json!({"mode":"latest"}),
        Some("recommended") => json!({"mode":"recommended"}),
        _ => {
            json!({"mode":"pinned","packageId":resolved["planned"]["packageId"],"version":resolved["planned"]["version"]})
        }
    }
}
pub fn resolve_config(ctx: &Context<'_>, dir: &Path, config: &Value) -> Result<Value> {
    let clean = || json!({"ok":true,"config":config,"policyPatch":null});
    if !config.is_object()
        || config.get("performanceMonitor").is_some()
        || !dir.is_absolute()
        || !dir.is_dir()
    {
        return Ok(clean());
    }
    let tx = Transaction::begin_restore(dir, true)?;
    let existing = tx.active_manifest()?.unwrap_or_default();
    let route = config["route"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| existing["route"].as_str())
        .unwrap_or_default();
    let encore = route == "encore";
    let graphics = matches!(route, "xemfg" | "xemfg-optiscaler" | "mfg-scene-feed");
    let exe = Path::new(config["exePath"].as_str().unwrap_or_default());
    let wuwa = route == "wuwa-proxy" || (route.is_empty() && wuwa::game_root(dir, exe).is_some());
    let apply = config["applyEnginePolicy"] == true;
    if apply {
        let expected = if wuwa { "wuwa-proxy" } else { route };
        let target = existing["game"]["exe"]
            .as_str()
            .filter(|s| !s.is_empty())
            .and_then(|rel| tx.safe(rel).ok());
        if !(encore || graphics || wuwa)
            || existing["route"] != expected
            || !exe.is_absolute()
            || target.is_none_or(|p| path_key(&p) != path_key(exe))
        {
            return Ok(
                json!({"ok":false,"code":"errPreviewExpired","message":ctx.text("安装路线或游戏程序已改变，请刷新后重新预览。","The installed route or executable changed. Refresh and preview again.")}),
            );
        }
    }
    if !(encore || graphics || wuwa) {
        return Ok(clean());
    }
    let component = if encore { "encore" } else { "mfg-universal" };
    let explicit = if encore {
        config.get("encorePackageId")
    } else if graphics {
        config["graphics"].get("mfgPackageId")
    } else {
        config.get("mfgPackageId")
    };
    let installed = if encore || graphics {
        existing["route"] == route
    } else {
        !existing["mfgLoader"].is_null() || !existing["mfg"]["backend"].is_null()
    };
    if explicit.is_none() && ((installed && !apply) || (route == "mfg-scene-feed" && !installed)) {
        return Ok(clean());
    }
    let saved = library(ctx).game_profile(dir)?;
    let policy = if let Some(value) = explicit {
        let id = value.as_str().context("无效的组件版本策略")?;
        if !symbolic(id) && !apply {
            let entry = if id.is_empty() {
                json!({"mode":"recommended"})
            } else {
                json!({"mode":"pinned","packageId":id})
            };
            return Ok(json!({"ok":true,"config":config,"policyPatch":{(component):entry}}));
        }
        option_policy(component, id)?
    } else {
        saved["policies"]
            .get(component)
            .cloned()
            .unwrap_or_else(|| json!({"mode":"recommended"}))
    };
    if explicit.is_none() && policy["mode"] == "recommended" && !apply {
        return Ok(clean());
    }
    let catalog = catalog(ctx, Some(dir), true)?;
    let scene = route == "mfg-scene-feed";
    let streamline = scene && hardware::cached_hardware(false)["gpu"]["nvidiaPresent"] != false;
    let resolved = resolve_engine(
        &json!({"component":component,"policy":policy,"library":catalog,
        "xeMfg":graphics&&!scene,"sceneFeed":scene,"requireStreamline":streamline}),
    );
    if resolved["unavailable"] == true || resolved["planned"].is_null() {
        return Ok(
            json!({"ok":false,"message":ctx.text("所选引擎版本当前不可用，请刷新组件库后重试。","Selected engine version is unavailable. Refresh the component library and try again.")}),
        );
    }
    let need = &resolved["needsDownload"];
    if !need.is_null() {
        return Ok(
            json!({"ok":false,"code":"errRuntimeComponents","message":ctx.text("需要先准备所选引擎组件缓存（不会修改游戏）。","Prepare required engine cache before preview (game files will not be modified)."),
            "dependencies":[need["dependency"]],"downloads":[{"name":need["name"],"size":need["size"]}]}),
        );
    }
    let target = if resolved["mode"] == "recommended" {
        json!("")
    } else {
        resolved["planned"]["packageId"].clone()
    };
    let mut next = config.clone();
    next.as_object_mut()
        .unwrap()
        .shift_remove("applyEnginePolicy");
    if encore {
        next["encorePackageId"] = target;
    } else if graphics {
        ensure!(
            next["graphics"].is_null() || next["graphics"].is_object(),
            "无效的图形参数"
        );
        next["graphics"]["mfgPackageId"] = target;
    } else {
        next["mfgPackageId"] = target;
    }
    Ok(json!({"ok":true,"config":next,"policyPatch":{(component):resolved_policy(&resolved)}}))
}
pub(super) fn replaceable(
    component: &str,
    policy: &Value,
    catalog: &Value,
    inventory: &Value,
    gpu: &Value,
) -> Value {
    resolve_replaceable(
        &json!({"component":component,"policy":policy,"library":catalog,"rows":inventory["rows"],
        "gpuSm":gpu["architecture"]["sm"],"nvidiaPresent":gpu["nvidiaPresent"]}),
    )
}
pub(super) fn save(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    ctx.backend.read(|s| assert_move_complete(s, dir))?;
    let patch = ctx.arg(1).as_object().context("无效的组件版本策略")?;
    initialize(ctx)?;
    let mut clean = json!({});
    let mut view = Value::Null;
    let mut inventory = Value::Null;
    for (component, value) in patch {
        ensure!(
            definitions().get(component).is_some() || component == "optiscaler",
            "无效的组件版本策略"
        );
        let mut policy = validate_policy(component, value)?;
        if policy.is_null() {
            policy = json!({"mode":"recommended"});
        }
        clean[component] = policy.clone();
        if policy["mode"] == "recommended" {
            continue;
        }
        if component == "optiscaler" {
            let version = deployment::resolve_opti_version(
                &policy,
                &deployment::list_opti_policy_builds(ctx),
            );
            ensure!(
                version["unavailable"] != true,
                ctx.text(
                    "所选 OptiScaler 版本未通过核验，无法保存。",
                    "Selected OptiScaler build is not verified."
                )
            );
            continue;
        }
        if view.is_null() {
            view = catalog(ctx, Some(dir), false)?;
        }
        let resolved = if engine(component) {
            resolve_engine(&json!({"component":component,"policy":policy,"library":view}))
        } else {
            if inventory.is_null() {
                inventory = review::inventory(ctx, dir)?;
            }
            let gpu = if component == "dlss-nr" {
                hardware::cached_hardware(false)["gpu"].clone()
            } else {
                Value::Null
            };
            replaceable(component, &policy, &view, &inventory, &gpu)
        };
        ensure!(
            !resolved["planned"].is_null() && resolved["unavailable"] != true,
            "所选组件版本当前不可用，请重新选择。"
        );
        if policy["mode"] == "pinned" {
            let planned = &resolved["planned"];
            if planned["packageId"].is_string() {
                clean[component] = resolved_policy(&resolved);
            } else {
                clean[component]["version"] = planned["version"].clone();
            }
        }
    }
    library(ctx).save_policies(dir, &clean)
}
