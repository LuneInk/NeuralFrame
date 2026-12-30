use super::*;
use crate::{
    backend::{Backend, Exclusive},
    components, deployment, desktop,
};
use neuralframe_engine::{
    history::known_folders,
    review::Review,
    storage::{preflight::assert_game_closed, transaction::Transaction},
};

fn folders(ctx: &Context<'_>) -> Vec<Value> {
    let mut games = ctx
        .backend
        .view
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .games
        .clone();
    ctx.backend.read(|state| {
        games.extend(
            state["hidden"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|dir| json!({"dir":dir})),
        );
        known_folders(state, &games)
    })
}
fn discover(ctx: &Context<'_>) -> Result<Vec<Value>> {
    let known = locations::collect(
        &ctx.backend.profile,
        &folders(ctx),
        &ctx.backend.history.deployment_rows()?,
    )?;
    Ok(locations::candidates(
        &known,
        &overlay::library(ctx).installed_records()?,
    ))
}
fn restore(ctx: &Context<'_>, target: &Value, tx: &mut Transaction) -> Result<Value> {
    let game = target["gameFiles"] == true;
    let overlays = overlay::library(ctx);
    let entries = target["overlays"].as_array().map_or(&[][..], Vec::as_slice);
    let store = Review::new(&ctx.backend.profile);
    for item in entries {
        overlays.validate_for_restore(item)?;
        if !game {
            store.assert_unlocked_within(path(&item["directory"]))?;
        }
    }
    let result = if game {
        deployment::restore_work(ctx, tx)?
    } else {
        assert_game_closed(tx.root(), None)?;
        json!({"ok":true})
    };
    if result["ok"] == true {
        for item in entries {
            overlays.stage_removal(tx, item)?;
        }
    }
    Ok(result)
}
fn preview(ctx: &Context<'_>) -> Result<Value> {
    let store = Review::new(&ctx.backend.profile);
    let request = json!({"kind":"restore"});
    ctx.backend.maintenance.reset.preview(
        || discover(ctx),
        |target| {
            ctx.backend
                .read(|s| locations::check_reset_target(s, target))?;
            store.plan_reviewed(path(&target["dir"]), &request, ctx, |_, tx| {
                restore(ctx, target, tx)
            })
        },
    )
}
fn apply(ctx: &Context<'_>) -> Value {
    let store = Review::new(&ctx.backend.profile);
    let request = json!({"kind":"restore"});
    ctx.backend.maintenance.reset.apply(
        ctx.arg(0),
        || discover(ctx),
        |event| ctx.emit("reset-progress", event),
        |target, signature| {
            ctx.backend
                .read(|s| locations::check_reset_target(s, target))?;
            let dir = path(&target["dir"]);
            let mut response = store.confirm_reviewed(
                &ctx.backend.sessions,
                dir,
                &request,
                signature,
                ctx,
                |_, tx| restore(ctx, target, tx),
            )?;
            if target["gameFiles"] == true {
                deployment::finish_restore(ctx, dir, &mut response)?;
            }
            Ok(response)
        },
    )
}
fn settings(ctx: &Context<'_>) -> Result<Value> {
    ctx.backend.reset_settings()?;
    ctx.backend.maintenance.reset.clear();
    ctx.backend.maintenance.previews.clear();
    desktop::tray_enabled(ctx.app, true);
    desktop::remember(ctx.app, false);
    // The main request handler refreshes overlay preferences after reset.
    Ok(json!(true))
}
fn with_cache(ctx: &Context<'_>) -> Result<Value> {
    let games = if ctx.has(0) {
        let restored = apply(ctx);
        if restored["ok"] != true {
            return Ok(restored);
        }
        restored["games"].clone()
    } else {
        locations::remember_backups(&ctx.backend.profile, &folders(ctx), &ctx.backend.snapshot())?;
        json!([])
    };
    // Preserve the current index until cleanup has protected all installed
    // and rollback versions, including legacy backups without a receipt.
    let mut result = match components::cache_operation(ctx, &Value::Null, true) {
        Ok(v) => v,
        Err(err) => return Ok(json!({"ok":false,"games":games,"message":err.to_string()})),
    };
    if result["ok"] != true {
        result["games"] = games;
        return Ok(result);
    }
    if !result["warning"].is_null() && result["warning"] != false && result["warning"] != "" {
        return Ok(json!({"ok":false,"games":games,"message":ctx.text(
            "部分组件缓存未能清理，已保留当前设置。请稍后重试。",
            "Some component cache files could not be removed. Settings were kept. Please try again.")}));
    }
    if let Err(e) = settings(ctx) {
        let reason = ctx.text(
            "缓存已清理，恢复设置失败。",
            "Cache cleared, but settings could not be reset.",
        );
        return Ok(json!({"ok":false,"games":games,"message":format!("{reason} {e}")}));
    }
    Ok(
        json!({"ok":true,"games":games,"removedPackages":result["removedPackages"],"removedBytes":result["removedBytes"]}),
    )
}
fn reserve<'a>(backend: &'a Backend, channel: &str) -> Result<Exclusive<'a>> {
    backend.exclusive().map_err(|error| {
        // Plain reset is a Promise<boolean>. A resolved {ok:false} from the
        // shared busy handler would be reported as success by the renderer.
        if channel == "reset" && error.to_string() == "errJobBusy" {
            error.context(if backend.english() {
                "Another operation is in progress. Try again shortly."
            } else {
                "另一项操作正在进行，请稍后重试。"
            })
        } else {
            error
        }
    })
}
pub(super) fn handle(ctx: &Context<'_>) -> Result<Value> {
    let _writer = reserve(ctx.backend, ctx.channel)?;
    match ctx.channel {
        "reset" => settings(ctx),
        "preview-reset-deployments" => preview(ctx),
        "reset-with-cache" => with_cache(ctx),
        _ => anyhow::bail!("Unknown reset request"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_reset_rejects_a_busy_writer_while_batch_resets_return_results() -> Result<()> {
        let profile = tempfile::tempdir()?;
        let backend = Backend::open(profile.path(), profile.path().into())?;
        backend.mutate(|settings| {
            settings["lang"] = json!("en");
            Ok(())
        })?;
        let writer = backend.exclusive()?;
        let busy = |name| reserve(&backend, name).err().unwrap().to_string();
        assert_eq!(
            busy("reset"),
            "Another operation is in progress. Try again shortly."
        );
        assert_eq!(busy("preview-reset-deployments"), "errJobBusy");
        assert_eq!(busy("reset-with-cache"), "errJobBusy");
        drop(writer);
        assert!(reserve(&backend, "reset").is_ok());
        Ok(())
    }
}
