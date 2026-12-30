//! Policy edits, preset applications and binary rollback all run through
//! the same review boundary. Presets address only explicitly named overrides.
use super::{catalog::*, *};
use crate::{hardware, review};
use neuralframe_engine::review::{
    managed::{patch_selection, save_choices},
    selection,
};

fn special(name: &str) -> bool {
    engine(name) || name == "optiscaler"
}
fn fields(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}
fn record(ctx: &Context<'_>, dir: &Path, mut result: Value, action: &str) -> Value {
    if result["ok"] == true
        && let Some(log) = result
            .as_object_mut()
            .and_then(|m| m.shift_remove("historyManifest"))
    {
        // The game transaction has committed. Surface any later history or
        // recent-list error without reporting a failed deployment.
        ctx.save_operation(dir, &log, action, |error| {
            let prior = result["recordWarning"].as_str().unwrap_or_default();
            let title = ctx.text("未能写入操作历史", "Could not save operation history");
            result["recordWarning"] = json!(format!("{prior}\n{title} · {error}").trim());
        });
    }
    result
}
fn changed(before: &Value, after: &Value) -> Value {
    let mut patch = json!({});
    for (key, _) in fields(before).chain(fields(after)) {
        if before.get(key) != after.get(key) {
            patch[key] = json!(after[key].as_str().unwrap_or_default());
        }
    }
    patch
}

pub(super) fn apply(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    ctx.backend
        .read(|s| neuralframe_engine::library::moves::assert_move_complete(s, dir))?;
    let lib = library(ctx);
    let profile = lib.game_profile(dir)?;
    let previous = &profile["selected"];
    let saved = &profile["policies"];
    let patch = ctx.arg(3) == "patch";
    let draft = ctx.arg(2);
    let from_preset = ctx.has(4);
    let has_draft = ctx.has(2);
    let mut candidates = Vec::<&str>::new();
    let mut policies = Value::Null;
    let mut changes = draft.clone();
    if patch {
        ensure!(
            draft.is_object()
                && fields(draft).all(|(name, value)| value.is_string() && !special(name)),
            "无效的版本选择"
        );
        if !from_preset {
            for (name, entry) in fields(saved) {
                if !special(name)
                    && draft.get(name).is_none()
                    && (entry["mode"] != "pinned"
                        || entry["packageId"] != previous[name]
                        || entry["candidateId"].is_string()
                        || entry["packId"].is_string())
                {
                    candidates.push(name);
                }
            }
        }
        for (name, value) in fields(draft) {
            if symbolic(value.as_str().unwrap()) {
                candidates.push(name);
            } else if saved.get(name).is_some() {
                policies[name] = option_policy(name, value.as_str().unwrap())?;
            }
        }
    } else {
        ensure!(!ctx.has(3), "无效的版本选择");
    }
    if !candidates.is_empty() {
        let view = catalog(ctx, Some(dir), false)?;
        let inventory = review::inventory(ctx, dir)?;
        ensure!(
            inventory["lock"].is_null(),
            "当前组合已锁定，请先解除锁定。"
        );
        let gpu = if candidates.contains(&"dlss-nr") {
            hardware::cached_hardware(false)["gpu"].clone()
        } else {
            Value::Null
        };
        let mut deps = vec![];
        let mut downloads = vec![];
        if policies.is_null() {
            policies = json!({});
        }
        for component in candidates {
            let policy = if let Some(s) = draft[component].as_str() {
                option_policy(component, s)?
            } else {
                saved[component].clone()
            };
            let resolved = replaceable(component, &policy, &view, &inventory, &gpu);
            ensure!(
                resolved["unavailable"] != true,
                "所选组件版本当前不可用：{}",
                definitions()[component]["name"]
                    .as_str()
                    .unwrap_or(component)
            );
            let need = &resolved["needsDownload"];
            if !need.is_null() {
                if !deps.contains(&need["dependency"]) {
                    deps.push(need["dependency"].clone());
                    downloads.push(json!({"name":need["name"],"size":need["size"]}));
                }
            } else if resolved["mode"] == "recommended"
                || resolved["planned"]["packageId"].is_string()
            {
                changes[component] = json!(
                    resolved["planned"]["packageId"]
                        .as_str()
                        .unwrap_or_default()
                );
                policies[component] = resolved_policy(&resolved);
            }
        }
        if !deps.is_empty() {
            return Ok(
                json!({"ok":false,"code":"errRuntimeComponents","message":ctx.text("需要先准备所选组件缓存（不会修改游戏）。","Prepare required component cache before preview (game files will not be modified)."),
                "dependencies":deps,"downloads":downloads}),
            );
        }
    }
    let selection = if patch {
        patch_selection(previous, &changes)
    } else if has_draft {
        changes.clone()
    } else {
        previous.clone()
    };
    ensure!(selection.is_object(), "无效的版本选择");
    let mut request = json!({"kind":"component-update","selection":selection,"previous":previous,"previousPolicies":saved});
    let mut install = selection.clone();
    if from_preset {
        let name = ctx
            .arg(4)
            .as_str()
            .filter(|s| patch && !s.trim().is_empty() && s.encode_utf16().count() <= 80)
            .context("无效的预设名称")?;
        let mut choices = json!({});
        for (key, id) in fields(&changes) {
            if previous[key].as_str().unwrap_or_default() != id {
                choices[key] = id.clone();
            }
        }
        install = patch_selection(&Value::Null, &choices);
        request["preset"] = json!({"name":name,"choices":choices});
    }
    ensure!(
        fields(&selection).next().is_some()
            || fields(previous).next().is_some()
            || !policies.is_null(),
        "请先选择组件版本"
    );
    if !policies.is_null() {
        request["policies"] = policies.clone();
    }
    let choices = if has_draft {
        changed(previous, &selection)
    } else {
        json!({})
    };
    let mut options = json!({"strict":true,"profileChoices":choices});
    if has_draft {
        options["previousSelection"] = previous.clone();
    }
    if from_preset {
        options["preset"] = request["preset"].clone();
    }
    let mut result = review::run(ctx, dir, &request, ctx.arg(1), |_, tx| {
        let result = if fields(&install).next().is_some() {
            selection::apply(&lib, tx, &install, &options)?
        } else {
            json!({"ok":true,"changed":0})
        };
        if result["ok"] == true && has_draft && !tx.preview() {
            let patch = if from_preset {
                &request["preset"]["choices"]
            } else {
                lib.validate_selection(&selection)?;
                &choices
            };
            tx.start()?;
            save_choices(&lib, tx, patch, previous, &policies)?;
        }
        Ok(result)
    })?;
    if result["ok"] == true
        && result.get("preview").is_none()
        && has_draft
        && lib.mark_used(&install).is_err()
    {
        let warning = ctx.text(
            "未能保存组件使用时间。",
            "Could not record component usage time.",
        );
        let prior = result["recordWarning"].as_str().unwrap_or_default();
        result["recordWarning"] = json!(format!("{prior}\n{warning}").trim());
    }
    Ok(record(ctx, dir, result, "component-update"))
}

pub(super) fn rollback(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    ctx.backend
        .read(|s| neuralframe_engine::library::moves::assert_move_complete(s, dir))?;
    let lib = library(ctx);
    let profile = lib.game_profile(dir)?;
    let id = ctx.arg(1).as_str().context("回滚记录已变化，请刷新列表")?;
    let plan = json!({"kind":"component-rollback","id":id,"selected":profile["selected"],"policies":profile["policies"]});
    let result = review::run(ctx, dir, &plan, ctx.arg(2), |_, tx| {
        selection::rollback(&lib, tx, id)
    })?;
    Ok(record(ctx, dir, result, "component-rollback"))
}

impl neuralframe_engine::review::batch::BatchHooks for Context<'_> {
    fn progress(&self, progress: Value) {
        self.emit("managed-updates-progress", progress);
    }
    fn applied(&self, dir: &Path, result: &mut Value) {
        *result = record(self, dir, result.take(), "component-update");
    }
    fn check_game(&self, dir: &Path) -> Result<()> {
        self.backend
            .read(|s| neuralframe_engine::library::moves::assert_move_complete(s, dir))
    }
}
pub(super) fn batch(ctx: &Context<'_>) -> Result<Value> {
    let lib = library(ctx);
    let backend = ctx.backend;
    if ctx.channel == "apply-managed-updates" {
        return backend
            .batch
            .apply(&lib, &backend.sessions, ctx.arg(0), ctx.arg(1), ctx);
    }
    backend.batch.clear();
    initialize(ctx)?;
    let snapshot = backend.snapshot();
    let mut games = snapshot["hidden"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|dir| json!({"dir":dir}))
        .collect::<Vec<_>>();
    games.extend_from_slice(&backend.view.lock().unwrap().games);
    backend.batch.preview(
        &lib,
        &neuralframe_engine::history::known_folders(&snapshot, &games),
        &snapshot,
        ctx,
    )
}
