//! Library and read-only inspection endpoints. Called on the blocking pool.
//! Never hold the profile or view lock while walking an installation.
use crate::{backend::Context, platform};
use anyhow::{Result, anyhow, bail, ensure};
use neuralframe_engine::{
    library::{self, details::Inspection, inspection},
    storage,
    windows_path::relative_child,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

mod batch;
mod library_view;
mod reads;

pub const CHANNELS: &[&str] = &[
    "library",
    "scan",
    "scan-cards",
    "details",
    "game-menu",
    "games-batch-scan",
    "games-batch-scan-state",
    "games-batch-scan-stop",
    "games-export-scan",
    "recents",
    "bundled-dlss-version",
    "launch-game",
    "restore-status",
    "set-api-override",
    "set-reshade-proxy",
];

fn absolute(value: &Value) -> Option<&Path> {
    value
        .as_str()
        .map(Path::new)
        .filter(|p| p.is_absolute() && !p.as_os_str().to_string_lossy().contains('\0'))
}

fn same(left: &Path, right: &Path) -> bool {
    library::preference_key(left, None) == library::preference_key(right, None)
}

fn payload(ctx: &Context<'_>) -> PathBuf {
    crate::components::payload(ctx)
}

pub fn inspect_options(ctx: &Context<'_>, profile: &Value) -> Value {
    let mut state = ctx.backend.snapshot();
    let overrides = if state["apiOverrides"].is_object() {
        state["apiOverrides"].take()
    } else {
        json!({})
    };
    let mut options = json!({"payloadDir":payload(ctx),"userDataDir":ctx.backend.profile,"apiOverrides":overrides});
    if !profile.is_null() {
        options["hardwareProfile"] = profile.clone();
    }
    options
}

static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn invalidate() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

pub fn inspect_for_ui(
    ctx: &Context<'_>,
    root: &Path,
    profile: &Value,
    priority: &Value,
) -> Result<Value> {
    Ok(inspect(ctx, root, profile, priority)?.scan.clone())
}

pub(crate) fn validate_root(root: &Path) -> Result<()> {
    ensure!(root.is_absolute() && root.is_dir(), "无效的游戏目录");
    Ok(())
}

fn inspect(
    ctx: &Context<'_>,
    root: &Path,
    profile: &Value,
    priority: &Value,
) -> Result<Arc<Inspection>> {
    validate_root(root)?;
    let state = ctx.backend.snapshot();
    let key = serde_json::to_string(&(
        GENERATION.load(Ordering::SeqCst),
        &ctx.backend.profile,
        library::preference_key(root, None),
        profile,
        &state["apiOverrides"],
    ))?;
    reads::inspect(key, priority == "selection", || {
        let scan = inspection::browse_game(root, &ctx.backend.profile);
        Inspection::prepare(root, scan, &state)
    })
}

fn details(ctx: &Context<'_>) -> Result<Value> {
    let root = absolute(ctx.arg(0)).ok_or_else(|| anyhow!("无效的游戏目录"))?;
    let inspection = match inspect(ctx, root, &Value::Null, ctx.arg(1)) {
        Ok(value) => value,
        Err(error) if error.to_string() == "SELECTION_SUPERSEDED" => {
            return Ok(json!({"ok":false,"cancelled":true}));
        }
        Err(error) => return Err(error),
    };
    let preferred = crate::deployment::resolved_opti_version(ctx, root);
    let mut response = inspection.details(root, &ctx.backend.snapshot(), &payload(ctx), &preferred);
    let id = crate::hardware::bind_targets(root, &response["exes"]);
    if !id.is_null() {
        response["targetPreflightId"] = id;
    }
    Ok(response)
}

use neuralframe_engine::maintenance::locations::has_backup as restorable;

fn set_preference(ctx: &Context<'_>) -> Result<Value> {
    let invalid = json!({"ok":false,"code":"errApiChoice"});
    let busy = json!({"ok":false,"code":"errJobBusy"});
    if ctx.backend.busy() {
        return Ok(busy);
    }
    let (Some(dir), Some(exe), Some(value)) = (
        absolute(ctx.arg(0)),
        ctx.arg(1).as_str(),
        ctx.arg(2).as_str(),
    ) else {
        return Ok(invalid);
    };
    let (section, default) = match ctx.channel {
        "set-api-override" if library::valid_api(value) => ("apiOverrides", "auto"),
        "set-reshade-proxy" if matches!(value, "dxgi" | "d3d11") => ("reshadeProxy", "dxgi"),
        _ => return Ok(invalid),
    };
    let scan = inspection::scan_game(dir, None);
    let Ok(_write) = ctx.backend.exclusive() else {
        return Ok(busy);
    };
    if !scan["exeCandidates"]
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item["path"] == exe))
    {
        return Ok(invalid);
    }
    let saved = ctx.backend.mutate(|state| {
        library::write_preference(
            &mut state[section],
            dir,
            Some(Path::new(exe)),
            json!(value),
            &json!(default),
        );
        Ok(())
    });
    if saved.is_err() {
        return Ok(json!({"ok":false,"code":"errApiSave"}));
    }
    Ok(json!({"ok":true}))
}

fn checked_launch_path(dir: &Path, file: &Path) -> Result<PathBuf> {
    // Fold case only for comparing roots. The preference key is not a file
    // name: Unicode lowercasing can change the number of code points.
    let rel = relative_child(dir, file)
        .filter(|rel| !rel.as_os_str().is_empty())
        .ok_or_else(|| anyhow!("errApiChoice"))?;
    Ok(storage::checked_child(dir, &rel.to_string_lossy())?)
}

fn launch(ctx: &Context<'_>) -> Result<Value> {
    let dir = absolute(ctx.arg(0)).ok_or_else(|| anyhow!("errApiChoice"))?;
    let id = ctx
        .backend
        .view
        .lock()
        .unwrap()
        .games
        .iter()
        .find(|game| absolute(&game["dir"]).is_some_and(|path| same(dir, path)))
        .and_then(|game| game["appid"].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    if let Some(id) = id {
        ensure!(
            id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit()),
            "errApiChoice"
        );
        platform::request(
            ctx.app,
            "external",
            json!(format!("steam://rungameid/{id}")),
        )?;
        return Ok(json!({"ok":true,"via":"steam"}));
    }
    let selected = if ctx.arg(1).is_null() {
        None
    } else {
        let file = absolute(ctx.arg(1)).ok_or_else(|| anyhow!("errApiChoice"))?;
        Some(checked_launch_path(dir, file)?)
    };
    let scan = inspection::scan_game(dir, selected.as_deref());
    let chosen = launch_target(dir, &scan, selected.as_deref(), &ctx.backend.snapshot())
        .ok_or_else(|| {
            if selected.is_some() {
                anyhow!(ctx.text(
                    "所选游戏程序已变化，请重新选择。",
                    "The selected executable has changed. Please select it again."
                ))
            } else {
                anyhow!("No game executable found")
            }
        })?;
    let file = absolute(&chosen["path"]).ok_or_else(|| anyhow!("errApiChoice"))?;
    let file = checked_launch_path(dir, file)?;
    ensure!(
        file.is_file()
            && file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
        "errApiChoice"
    );
    platform::request(ctx.app, "open", json!(file))?;
    Ok(json!({"ok":true,"via":"exe","exe":file}))
}

fn launch_target<'a>(
    dir: &Path,
    scan: &'a Value,
    requested: Option<&Path>,
    state: &Value,
) -> Option<&'a Value> {
    let items = scan["exeCandidates"].as_array()?;
    if let Some(file) = requested {
        return items.iter().find(|item| {
            absolute(&item["path"]).is_some_and(|exe| same(exe, file)) && file.is_file()
        });
    }
    if scan["install"].is_null() && items.len() > 1 {
        let mut configured = items.iter().filter(|item| {
            absolute(&item["path"]).is_some_and(|path| {
                ["apiOverrides", "reshadeProxy"]
                    .iter()
                    .any(|name| library::read_preference(&state[*name], dir, Some(path)).is_some())
            })
        });
        if let Some(exe) = configured.next()
            && configured.next().is_none()
        {
            return Some(exe);
        }
    }
    scan["chosen"].is_object().then_some(&scan["chosen"])
}

pub fn handle(ctx: &Context<'_>) -> Result<Value> {
    match ctx.channel {
        "library" => library_view::library(ctx),
        "details" => details(ctx),
        "scan" | "scan-cards" => library_view::scan_cards(ctx),
        "game-menu" => library_view::menu(ctx),
        "games-batch-scan"
        | "games-batch-scan-state"
        | "games-batch-scan-stop"
        | "games-export-scan" => batch::handle(ctx),
        "recents" => library_view::recents(ctx),
        "bundled-dlss-version" => Ok(json!(inspection::bundled_dlss_version(&payload(ctx)))),
        "restore-status" => Ok(
            json!({"canRestore":absolute(ctx.arg(0)).map(restorable).transpose()?.unwrap_or(false)}),
        ),
        "launch-game" => {
            Ok(launch(ctx).unwrap_or_else(|err| json!({"ok":false,"message":err.to_string()})))
        }
        "set-api-override" | "set-reshade-proxy" => set_preference(ctx),
        _ => bail!("未知的游戏库操作"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_preserves_the_actual_filename_and_checks_the_selected_root() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let game = temp.path().join("Game");
        let executable = game.join("İstanbul.exe");
        std::fs::create_dir(&game)?;
        std::fs::write(&executable, b"fixture")?;
        let selected = temp.path().join(r"GAME\Bin\..\İstanbul.exe");
        let checked = checked_launch_path(&game, &selected)?;
        assert_eq!(checked, executable);
        assert!(checked.is_file());
        assert!(checked_launch_path(&game, &game).is_err());
        assert!(checked_launch_path(&game, &game.join(r"..\GameTwo\Launcher.exe")).is_err());
        Ok(())
    }

    #[test]
    fn launch_uses_an_existing_request_or_a_single_configured_candidate() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let first = root.join("Launcher.exe");
        let second = root.join("Game.exe");
        let absent = root.join("Missing.exe");
        std::fs::write(&first, b"fixture")?;
        std::fs::write(&second, b"fixture")?;
        let mut scan = json!({"chosen":{"path":first},"exeCandidates":[{"path":first},{"path":second},{"path":absent}]});
        let mut state = json!({});
        let requested = |s: &Value, f: Option<&Path>, p: &Value| {
            launch_target(root, s, f, p).map(|v| v["path"].clone())
        };
        assert_eq!(requested(&scan, None, &state), Some(json!(first)));
        assert_eq!(requested(&scan, Some(&second), &state), Some(json!(second)));
        assert!(requested(&scan, Some(&absent), &state).is_none());
        library::write_preference(
            &mut state["apiOverrides"],
            root,
            Some(&second),
            json!("d3d12"),
            &json!("auto"),
        );
        assert_eq!(requested(&scan, None, &state), Some(json!(second)));
        scan["install"] = json!({"route":"native"});
        assert_eq!(requested(&scan, None, &state), Some(json!(first)));
        assert_eq!(requested(&scan, Some(&second), &state), Some(json!(second)));
        scan["install"] = Value::Null;
        library::write_preference(
            &mut state["reshadeProxy"],
            root,
            Some(&first),
            json!("d3d11"),
            &json!("dxgi"),
        );
        assert_eq!(requested(&scan, None, &state), Some(json!(first)));
        Ok(())
    }
}
