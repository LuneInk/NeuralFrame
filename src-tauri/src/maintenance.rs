//! Native management of custom add-ons, overlays, diagnostics and reset.
mod addons;
mod diagnostics;
mod overlay;
mod reset;
use crate::{backend::Context, platform};
use anyhow::Result;
use neuralframe_engine::maintenance::locations;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct State {
    reset: neuralframe_engine::maintenance::reset::Reset,
    previews: std::sync::Arc<neuralframe_engine::maintenance::diagnostics::Previews>,
}

fn path(value: &Value) -> &Path {
    Path::new(value.as_str().unwrap_or_default())
}

pub const CHANNELS: &[&str] = &[
    "addons",
    "addon-toggle",
    "addon-pick",
    "save-monitor-addon",
    "addon-save",
    "addon-remove",
    "overlay-list",
    "overlay-add",
    "overlay-remove",
    "overlay-install",
    "overlay-uninstall",
    "overlay-source",
    "reset",
    "preview-reset-deployments",
    "reset-with-cache",
    "preview-diagnostics",
    "discard-diagnostics-preview",
    "save-diagnostics",
];
pub fn handle(ctx: &Context<'_>) -> Result<Value> {
    match ctx.channel {
        "addons" | "addon-toggle" | "addon-pick" | "save-monitor-addon" | "addon-save"
        | "addon-remove" => addons::handle(ctx),
        name if name.starts_with("overlay-") => Ok(overlay::handle(ctx)),
        "reset" => reset::handle(ctx),
        "preview-reset-deployments" | "reset-with-cache" => match reset::handle(ctx) {
            // These two IPC handlers use exclusiveMutation in Electron.
            // The reset dialog expects a failure response even when reading
            // a damaged receipt fails before the first plan is created.
            Err(err) if err.to_string() != "errJobBusy" => {
                Ok(json!({"ok":false,"message":err.to_string()}))
            }
            other => other,
        },
        "preview-diagnostics" | "discard-diagnostics-preview" | "save-diagnostics" => {
            Ok(diagnostics::handle(ctx))
        }
        _ => anyhow::bail!("Unknown maintenance request"),
    }
}

pub fn tracked_dirs(ctx: &Context<'_>) -> Result<Vec<PathBuf>> {
    locations::tracked(
        &ctx.backend.profile,
        &ctx.backend.history.deployment_rows()?,
    )
}
