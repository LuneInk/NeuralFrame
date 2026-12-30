//! Desktop boundary for a reviewed change. Consent comes from a native dialog,
//! and the renderer receives a single-use opaque token rather than authority
//! to select files, waive a prerequisite, or assert a successful check.
use crate::{backend::Context, hardware, platform};
use anyhow::{Result, ensure};
use neuralframe_engine::{
    library::moves::assert_move_complete,
    review::{self, Hooks, Review},
    storage::transaction::Transaction,
};
use serde_json::{Value, json};
use std::{path::Path, sync::LazyLock};
pub const CHANNELS: &[&str] = &["component-inventory", "component-lock"];

static TEXT: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../src/shared/native-dialogs.json"))
        .expect("desktop dialog translations")
});
pub fn feature(ctx: &Context<'_>, key: &str) -> String {
    TEXT[if ctx.backend.english() { "en" } else { "zh" }][key]
        .as_str()
        .unwrap_or(key)
        .into()
}
impl Hooks for Context<'_> {
    fn checks(&self, dir: &Path, info: &Value) -> Result<Vec<Value>> {
        Ok(hardware::review(self.app, dir, info)?
            .as_array()
            .cloned()
            .unwrap_or_default())
    }
    fn consent(&self, dir: &Path, risk: &Value) -> Result<bool> {
        let t = |key: &str| feature(self, key);
        let anti = risk["antiCheat"].is_object();
        let opti = &risk["opti"];
        if !anti && opti.is_null() {
            return Ok(true);
        }
        let mut details = vec![];
        let mut options = if anti {
            details.push(format!(
                "{}\n\n{}\n{}",
                t("antiCheatWarning"),
                dir.display(),
                risk["exe"].as_str().unwrap_or("")
            ));
            json!({"type":"warning","title":t("antiCheatWarningTitle"),"message":t("antiCheatWarningTitle"),"buttons":[t("cancel"),t("antiCheatContinue")],"defaultId":0,"cancelId":0,"noLink":true})
        } else {
            json!({"type":"warning","title":"OptiScaler DLSS-NR","message":t("optiConfirm"),"buttons":[t("installOpti"),t("cancel")],"defaultId":1,"cancelId":1,"noLink":true})
        };
        if !opti.is_null() {
            if anti {
                details.push(t("optiConfirm"));
            }
            details.push(format!(
                "OptiScaler {}",
                opti["version"].as_str().unwrap_or_default()
            ));
            for key in ["devices", "warnings", "notes"] {
                details.extend(
                    opti[key]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned),
                );
            }
        }
        options["detail"] = json!(details.join("\n\n"));
        let answer = platform::request(self.app, "confirm", options)?;
        Ok(answer["response"] == if anti { 1 } else { 0 })
    }
}
pub fn inventory(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    ctx.backend.read(|state| assert_move_complete(state, dir))?;
    Review::new(&ctx.backend.profile).inventory(dir)
}
pub fn handle(ctx: &Context<'_>) -> Result<Value> {
    let dir = Path::new(ctx.arg(0).as_str().unwrap_or_default());
    if ctx.channel == "component-inventory" {
        if ctx.backend.busy() {
            return Ok(json!({"ok":false,"message":"安装操作进行中，请完成后再刷新组件清单。"}));
        }
        return Ok(inventory(ctx, dir).unwrap_or_else(|e| review::response(&e)));
    }
    let _guard = ctx.backend.exclusive()?;
    let lock = || -> Result<Value> {
        ensure!(ctx.arg(1).is_boolean(), "无效的锁定状态");
        ctx.backend.read(|s| assert_move_complete(s, dir))?;
        let result = Review::new(&ctx.backend.profile).set_lock(dir, ctx.arg(1) == true)?;
        ctx.backend.sessions.invalidate(dir);
        Ok(result)
    };
    Ok(lock().unwrap_or_else(|e| review::response(&e)))
}
pub fn run(
    ctx: &Context<'_>,
    dir: &Path,
    plan: &Value,
    token: &Value,
    work: impl FnMut(&Value, &mut Transaction) -> Result<Value>,
) -> Result<Value> {
    let apply = || -> Result<Value> {
        ctx.backend.read(|s| assert_move_complete(s, dir))?;
        Review::new(&ctx.backend.profile).run(&ctx.backend.sessions, dir, plan, token, ctx, work)
    };
    Ok(apply().unwrap_or_else(|e| review::response(&e)))
}

pub fn managed(
    ctx: &Context<'_>,
    dir: &Path,
    request: &Value,
    token: &Value,
    policy_patch: &Value,
    mut work: impl FnMut(&Value, &mut Transaction) -> Result<Value>,
) -> Result<Value> {
    use neuralframe_engine::{
        library::inspection,
        review::{
            managed::{configure, resolve_selection, save_choices},
            selection,
        },
    };
    let apply = || -> Result<Value> {
        ctx.backend.read(|s| assert_move_complete(s, dir))?;
        let lib = crate::components::library(ctx);
        let profile = lib.game_profile(dir)?;
        let saved = &profile["selected"];
        let mut request = request.clone();
        if request["kind"] == "enhanced" && request["config"].get("performanceMonitor").is_none() {
            if request["config"]["route"]
                .as_str()
                .is_none_or(str::is_empty)
                && Transaction::begin_restore(dir, true)?
                    .active_manifest()?
                    .is_some_and(|m| m["route"] == "encore")
            {
                request["config"]["route"] = json!("encore");
            }
            if request["config"]["route"] == "encore"
                && saved["dlss-nr"].is_string()
                && request["config"]["encore"].get("runtimeFiles").is_none()
                && request["config"]["exePath"]
                    .as_str()
                    .is_none_or(str::is_empty)
                && let Some(file) = inspection::scan_game(dir, None)["chosen"]["path"].as_str()
            {
                request["config"]["exePath"] = json!(file);
            }
        }
        let resolved = resolve_selection(&lib, dir, saved, &request)?;
        let selected = &resolved["selection"];
        let has_selection = selected.as_object().is_some_and(|m| !m.is_empty());
        let clear = resolved["clearComponentModel"].is_string();
        let mut plan = resolved["request"].clone();
        plan["previousPolicies"] = profile["policies"].clone();
        plan["enginePolicyPatch"] = policy_patch.clone();
        if has_selection {
            plan["componentSelection"] = selected.clone();
        }
        if clear {
            plan["clearComponentModel"] = resolved["clearComponentModel"].clone();
        }
        let mut result = run(ctx, dir, &plan, token, |reviewed, tx| {
            if has_selection {
                configure(tx, &lib, selected)?;
            }
            let mut installed = work(&reviewed["config"], tx)?;
            if installed["ok"] == false {
                return Ok(installed);
            }
            if has_selection {
                let remaining = tx.component_remaining.clone();
                let update = if remaining.as_object().is_some_and(|m| !m.is_empty()) {
                    selection::apply(&lib, tx, &remaining, &json!({}))?
                } else {
                    json!({"ok":true,"changed":0})
                };
                if installed.is_object() {
                    installed["componentUpdate"] = update;
                }
            }
            if clear || !policy_patch.is_null() {
                let mut changes = json!({});
                if clear {
                    changes["dlss-nr"] = json!("");
                    if let Some(mut manifest) = tx.active_manifest()?
                        && let Some(fields) = manifest["componentSelection"].as_object_mut()
                        && fields.remove("dlss-nr").is_some()
                    {
                        tx.save_manifest(&manifest)?;
                    }
                    tx.notice("应用后将清除此游戏原先指定的神经渲染组件版本。");
                }
                if !tx.preview() {
                    tx.start()?;
                    save_choices(&lib, tx, &changes, saved, policy_patch)?;
                }
            }
            Ok(installed)
        })?;
        if result["ok"] == true && result.get("preview").is_none() {
            match Transaction::begin_restore(dir, true).and_then(|tx| tx.active_manifest()) {
                Ok(Some(manifest)) => ctx.record(dir, &manifest, "install"),
                Ok(None) => (),
                Err(e) => {
                    let warning = result["recordWarning"].as_str().unwrap_or_default();
                    result["recordWarning"] = json!(format!("{warning}\n{e}").trim());
                }
            }
        }
        Ok(result)
    };
    let mut apply = apply;
    Ok(apply().unwrap_or_else(|e| review::response(&e)))
}
