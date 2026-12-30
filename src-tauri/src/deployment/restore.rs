use super::*;
use neuralframe_engine::{
    library::write_preference,
    storage::{
        preflight::assert_game_closed,
        restore::{self, has_pending_recovery, recoverable_manifest},
        transaction::Transaction,
    },
};
use std::collections::HashSet;
use tauri::Manager;

fn selection_count(profile: &Value) -> usize {
    let entries = |key: &str| profile[key].as_object().into_iter().flatten();
    entries("selected")
        .map(|(k, _)| k)
        .chain(
            entries("policies")
                .filter(|(_, v)| v["mode"] != "recommended")
                .map(|(k, _)| k),
        )
        .collect::<HashSet<_>>()
        .len()
}

fn restore_choices(
    backend: &crate::backend::Backend,
    lib: &neuralframe_engine::components::Library,
    dir: &Path,
) -> Result<Value> {
    let profile = lib.game_profile(dir)?;
    let opti =
        backend.read(|state| read_preference(&state["optiscalerVersion"], dir, None).cloned());
    Ok(
        json!({"selected":profile["selected"],"policies":profile["policies"],"optiscalerVersion":opti}),
    )
}

/// Shared by single-game and bulk reset review. Recovery uses a verified
/// receipt even when the original game executable has since been removed.
pub fn restore_work(ctx: &Context<'_>, tx: &mut Transaction) -> Result<Value> {
    let dir = tx.root().to_owned();
    let pending = has_pending_recovery(&dir);
    let active = match tx.active_manifest() {
        Ok(manifest) => manifest,
        Err(_) if pending => None,
        Err(err) => return Err(err.into()),
    };
    let mut old = active;
    if old.is_none() && !pending {
        old = recoverable_manifest(&dir)?.map(|archive| archive["manifest"].clone());
        if old.is_none() {
            return Ok(json!({"ok":false,"code":"errNoBackup"}));
        }
    }
    let exe = old
        .as_ref()
        .and_then(|m| m["game"]["exe"].as_str())
        .map(|rel| tx.safe(rel))
        .transpose();
    let exe = match exe {
        Ok(exe) => exe,
        Err(_) if pending => None,
        Err(err) => return Err(err.into()),
    };
    let preview = tx.preview();
    if !preview {
        assert_game_closed(&dir, exe.as_deref())?;
        tx.check_restore_choices(|| restore_choices(ctx.backend, &library(ctx), &dir))?;
    }
    let app = ctx.app.clone();
    let mut result = restore::run_with_finish(
        tx,
        &ctx.backend.profile,
        &mut |mut event| {
            if !preview && event["code"] != "restoreDone" {
                event["dir"] = json!(dir);
                ctx.emit("job", event)
            }
        },
        move |tx| {
            let backend = app.state::<crate::backend::Backend>();
            let lib =
                neuralframe_engine::components::Library::new(&backend.profile, &backend.resources);
            tx.check_restore_choices(|| restore_choices(&backend, &lib, tx.root()))?;
            neuralframe_engine::review::managed::clear_choices(&lib, tx)?;
            let dir = tx.root();
            if backend
                .read(|state| read_preference(&state["optiscalerVersion"], dir, None).is_some())
            {
                let default = &optiscaler::releases()[0]["version"];
                backend.mutate(|state| {
                    write_preference(
                        &mut state["optiscalerVersion"],
                        dir,
                        None,
                        default.clone(),
                        default,
                    );
                    Ok(())
                })?;
            }
            Ok(())
        },
    )?;
    if preview {
        let count = if result["finishRestore"] == true {
            let choices = restore_choices(ctx.backend, &library(ctx), &dir)?;
            let count = selection_count(&choices);
            result["restoreChoices"] = choices;
            count
        } else {
            0
        };
        result["clearedSelections"] = json!(count);
    }
    Ok(result)
}

/// Only called on the response of the commit, never a preview. A successful
/// cleanup-only pass must leave newer component selections alone.
pub fn finish_restore(ctx: &Context<'_>, dir: &Path, response: &mut Value) -> Result<()> {
    if response["ok"] != true || !response["finishRestore"].is_boolean() {
        return Ok(());
    }
    let manifest = &response["inventoryManifest"];
    let restored = manifest.is_object();
    if restored {
        ctx.emit("job",json!({"code":"restoreDone","dir":dir,"params":{"date":manifest["date"],"route":manifest["route"],"game":manifest["game"],
            "replaced":manifest["replaced"].as_array().map_or(0,Vec::len),"added":manifest["added"].as_array().map_or(0,Vec::len)}}));
    }
    ctx.record(
        dir,
        if restored { manifest } else { &Value::Null },
        if restored { "restore" } else { "recovery" },
    );
    let cleanup = if manifest["labOverlay"].is_object() {
        neuralframe_engine::components::safe(
            dir,
            manifest["game"]["exe"].as_str().unwrap_or_default(),
        )
        .and_then(|file| {
            neuralframe_engine::maintenance::overlay::cleanup_missing(
                &ctx.backend.profile,
                file.parent().unwrap_or(dir),
            )
        })
        .err()
    } else {
        None
    };
    let obj = response.as_object_mut().unwrap();
    if let Some(error) = cleanup {
        obj.insert("recordWarning".to_owned(), json!(error.to_string()));
    }
    obj.shift_remove("inventoryManifest");
    obj.shift_remove("finishRestore");
    Ok(())
}

pub fn restore_game(ctx: &Context<'_>, dir: &Path, token: &Value) -> Result<Value> {
    let mut response = crate::review::run(ctx, dir, &json!({"kind":"restore"}), token, |_, tx| {
        restore_work(ctx, tx)
    })?;
    if let Err(error) = finish_restore(ctx, dir, &mut response) {
        response["recordWarning"] = json!(error.to_string());
    }
    if response["ok"] != true
        && (matches!(
            response["code"].as_str(),
            Some(
                "errBackendRecovery"
                    | "errRecoveryProcess"
                    | "errBackupInvalid"
                    | "errPreviewChanged"
                    | "errPreviewExpired"
            )
        ) || (response["code"] != "errJobBusy"
            && dir.is_absolute()
            && has_pending_recovery(dir)))
    {
        response["recoveryBlocked"] = json!(true);
    }
    Ok(response)
}
