//! Native game deployment commands. Resolve picker preferences from the same
//! component record used by review and installation.
use crate::{backend::Context, components::library};
use anyhow::{Result, bail, ensure};
use neuralframe_engine::{
    components::normalize_policies,
    library::{moves::assert_move_complete, read_preference},
    storage::optiscaler,
};
use serde_json::{Value, json};
use std::path::Path;
mod install;
mod restore;
pub use restore::{finish_restore, restore_game, restore_work};

pub fn combined(
    ctx: &Context<'_>,
    tx: &mut neuralframe_engine::storage::transaction::Transaction,
    config: &Value,
) -> Result<Value> {
    combined_with_consent(ctx, tx, config, None)
}
fn combined_with_consent(
    ctx: &Context<'_>,
    tx: &mut neuralframe_engine::storage::transaction::Transaction,
    config: &Value,
    accepted: Option<bool>,
) -> Result<Value> {
    use neuralframe_engine::library::{
        api_preference, inspection::scan_game, reshade_proxy, with_game_api,
    };
    let dir = tx.root().to_path_buf();
    let mut options = tx.claim_graphics_model(&library(ctx), config)?;
    let hardware = crate::hardware::cached_hardware(false);
    let scan = scan_game(
        &dir,
        options["exePath"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(Path::new),
    );
    if let Some(exe) = scan["chosen"]["path"].as_str().map(Path::new) {
        let state = ctx.backend.snapshot();
        if options.get("apiOverride").is_none() {
            options["apiOverride"] = json!(api_preference(&state, &dir, exe));
        }
        if options.get("reshadeProxy").is_none() {
            options["reshadeProxy"] = json!(reshade_proxy(&state, &dir, exe));
        }
    }
    let scan = with_game_api(&scan, options["apiOverride"].as_str().unwrap_or_default());
    options["detectedHardware"] = hardware;
    options["antiCheatAcknowledged"] = json!(accepted.unwrap_or_else(|| {
        options.get("performanceMonitor").is_some()
            || matches!(options["route"].as_str(), Some("hud" | "encore"))
            || neuralframe_engine::storage::backend::COMPONENT_ROUTES
                .contains(&options["route"].as_str().unwrap_or_default())
    }));
    options["userDataDir"] = json!(ctx.backend.profile);
    options["resources"] = json!(ctx.backend.resources);
    options["payloadDir"] = json!(crate::components::payload(ctx));
    let preview = tx.preview();
    neuralframe_engine::storage::combined::apply(tx, &scan, &options, &mut |mut event| {
        if !preview {
            event["dir"] = json!(dir);
            ctx.emit("job", event);
        }
    })
}

pub const CHANNELS: &[&str] = &[
    "optiscaler-builds",
    "set-optiscaler-build",
    "restore",
    "install",
];
pub fn list_opti_policy_builds(ctx: &Context<'_>) -> Value {
    optiscaler::available_builds(&ctx.backend.profile, &library(ctx))
}
pub fn resolve_opti_version(policy: &Value, builds: &Value) -> Value {
    optiscaler::resolve_version(policy, builds, None)
}

fn preferred(ctx: &Context<'_>, dir: &Path, strict: bool, builds: Option<&Value>) -> Result<Value> {
    let default = &optiscaler::releases()[0]["version"];
    if !dir.is_absolute() {
        return Ok(default.clone());
    }
    let prefs = ctx.backend.snapshot();
    let previous = read_preference(&prefs["optiscalerVersion"], dir, None)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let saved = if dir.exists() {
        match library(ctx).game_profile(dir) {
            Ok(saved) => saved,
            Err(error) if strict => return Err(error),
            Err(_) => return Ok(previous.map_or_else(|| default.clone(), Value::from)),
        }
    } else {
        Value::Null
    };
    let normalized = normalize_policies(&saved["policies"], &Value::Null, previous);
    let policy = &normalized["optiscaler"];
    if policy.is_null() || policy["mode"] == "recommended" {
        return Ok(default.clone());
    }
    let available;
    let builds = match builds {
        Some(value) => value,
        None => {
            available = list_opti_policy_builds(ctx);
            &available
        }
    };
    let selected = resolve_opti_version(policy, builds);
    if let Some(version) = selected["planned"]["buildVersion"].as_str() {
        return Ok(json!(version));
    }
    if strict {
        bail!(ctx.text(
            "所选 OptiScaler 版本当前不可用，请重新选择。",
            "The selected OptiScaler build is unavailable. Choose another version."
        ))
    }
    Ok(policy.get("buildVersion").unwrap_or(default).clone())
}

pub fn resolved_opti_version(ctx: &Context<'_>, dir: &Path) -> Value {
    preferred(ctx, dir, false, None)
        .unwrap_or_else(|_| optiscaler::releases()[0]["version"].clone())
}

pub fn handle(ctx: &Context<'_>) -> Result<Value> {
    let dir = Path::new(ctx.arg(0).as_str().unwrap_or_default());
    match ctx.channel {
        "install" => {
            let _guard = ctx.backend.exclusive()?;
            install::request(ctx, dir)
        }
        "restore" => {
            let _guard = ctx.backend.exclusive()?;
            restore_game(ctx, dir, ctx.arg(1))
        }
        "optiscaler-builds" => {
            let builds = list_opti_policy_builds(ctx);
            Ok(json!({"current":preferred(ctx,dir,false,Some(&builds))?,"builds":builds}))
        }
        "set-optiscaler-build" => {
            if dir.as_os_str().is_empty() {
                return Ok(Value::Null);
            }
            let _guard = ctx.backend.exclusive()?;
            let version = ctx.arg(1);
            ensure!(
                list_opti_policy_builds(ctx)
                    .as_array()
                    .is_some_and(|builds| builds.iter().any(|b| &b["version"] == version)),
                ctx.text(
                    "此版本当前不可选，请刷新组件库。",
                    "This version is unavailable. Refresh the component library."
                )
            );
            assert_move_complete(&ctx.backend.snapshot(), dir)?;
            library(ctx).save_policies(
                dir,
                &json!({"optiscaler":{"mode":"pinned","buildVersion":version}}),
            )?;
            Ok(version.clone())
        }
        _ => bail!("未知部署命令"),
    }
}
