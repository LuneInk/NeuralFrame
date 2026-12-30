//! The executable and hardware checks are derived afresh even after a user
//! has confirmed the plan. Never accept a risk acknowledgement from IPC.
use super::*;
use neuralframe_engine::review::{Failure, Hooks};
use neuralframe_engine::storage::optiscaler::devices::{blackwell, supported};
fn facts(
    ctx: &Context<'_>,
    dir: &Path,
    target: &Value,
    route: &str,
    version: Option<&str>,
) -> Value {
    let exe = Path::new(text(&target["path"]));
    let detected = compatibility::anti_cheat_details(dir, Some(exe));
    let mut facts =
        json!({"route":route,"exe":exe,"api":target["api"],"bitness":target["bitness"]});
    if detected["antiCheatWarning"] == true {
        let mut components = rows(&detected["antiCheatComponents"]).to_vec();
        components.sort_by(|a, b| text(a).cmp(text(b)));
        facts["antiCheat"] = json!({"components":components});
    }
    if let Some(version) = version.filter(|v| !v.is_empty() && route == "optiscaler") {
        let gpu = hardware::gpu_info();
        let mut devices: Vec<_> = gpu
            .iter()
            .map(|(n, d)| {
                [n.as_str(), d.as_str()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" — ")
            })
            .filter(|s| !s.is_empty())
            .collect();
        devices.sort();
        let tr = |key: &str| crate::review::feature(ctx, key);
        if devices.is_empty() {
            devices.push(tr("errOptiHardware"));
        }
        let mut warnings = Vec::new();
        if !gpu.is_empty() {
            if !gpu.iter().any(|(name, _)| blackwell(name)) {
                warnings.push(tr("optiCardOld"));
            }
            if !gpu.iter().any(|(name, driver)| supported(name, driver)) {
                warnings.push(tr("optiDriverOld"));
            }
        }
        facts["opti"] = json!({"version":version,"devices":devices,"warnings":warnings,"notes":(["optiHint","optiBridgeHint","backendHint"].map(tr))});
    }
    facts
}

pub(super) fn inspect(
    ctx: &Context<'_>,
    tx: &mut Transaction,
    target: &Value,
    route: &str,
    version: Option<&str>,
) -> Result<bool> {
    let risk = facts(ctx, tx.root(), target, route, version);
    if !tx.preview() {
        if !tx.reviewed_install.is_null() {
            if tx.reviewed_install != risk {
                return Err(rejected(
                    "errPreviewChanged",
                    "安装目标或风险提示已变化，请重新预览。",
                ));
            }
        } else if !ctx.consent(tx.root(), &risk)? {
            return Err(Failure(json!({"ok":false,"cancelled":true})).into());
        }
    }
    let accepted = risk["antiCheat"].is_object();
    tx.install_risk = risk;
    Ok(accepted)
}

pub(super) fn prerequisite(
    ctx: &Context<'_>,
    tx: &Transaction,
    bits: u32,
    dir: &Path,
    feature: &str,
    extra: &[&str],
) -> Result<()> {
    if tx.preview() {
        return Ok(());
    }
    let files = hardware::missing_vc(bits, dir, extra);
    if files.is_empty() {
        return Ok(());
    }
    let arch = if bits == 32 { "x86" } else { "x64" };
    let reason = format!(
        "{} ({arch})",
        crate::review::feature(ctx, "runtimeRequiredHint")
    );
    Err(Failure(json!({"ok":false,"code":"errPrerequisite","outcome":"notStarted","message":reason,"checks":[{
        "id":format!("vc-{}-{arch}-missing",feature.to_lowercase()),"feature":feature,"level":"block","action":"vcRuntime","files":files,"reason":reason
    }]})).into())
}
