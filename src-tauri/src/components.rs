//! Desktop component operations. Only choices resolved from the catalog can
//! become installable paths or download sources.
use crate::{backend::Context, platform};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use neuralframe_engine::{archive, components::*, storage};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, atomic::AtomicBool},
};
use tauri::Manager;
mod actions;
mod catalog;
mod transfers;
pub use catalog::resolve_config;

pub const CHANNELS: &[&str] = &[
    "component-prepare",
    "component-cancel-prepare",
    "library-check",
    "library-github-token",
    "library-download",
    "library-cancel",
    "preview-managed-updates",
    "apply-managed-updates",
    "open-component-folder",
    "open-project",
    "library-selection",
    "library-select",
    "library-import",
    "library-components",
    "library-save-policies",
    "library-apply",
    "library-rollback",
    "library-check-runtime",
    "library-removal-versions",
    "library-remove-versions",
    "library-cache-info",
    "library-clean-cache",
];

#[derive(Default)]
pub struct State {
    initialized: Mutex<Option<Vec<String>>>,
    jobs: transfers::Jobs,
}
pub fn stop_checks(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<State>() {
        state.jobs.stop_checks()
    }
}
pub fn library(ctx: &Context<'_>) -> Library {
    Library::new(&ctx.backend.profile, &ctx.backend.resources)
}
pub fn payload(ctx: &Context<'_>) -> PathBuf {
    neuralframe_engine::runtime::view_path(&ctx.backend.profile)
}
pub fn require_runtime(ctx: &Context<'_>, options: &Value) -> Result<()> {
    neuralframe_engine::runtime::Cache::new(&library(ctx)).require(options)
}
pub fn initialize(ctx: &Context<'_>) -> Result<Vec<String>> {
    let state = ctx.app.state::<State>();
    let mut warnings = state
        .initialized
        .lock()
        .map_err(|_| anyhow!("组件目录正忙"))?;
    if let Some(result) = warnings.as_ref() {
        return Ok(result.clone());
    }
    let result = library(ctx).initialize()?;
    *warnings = Some(result.clone());
    Ok(result)
}
pub fn invalidate(ctx: &Context<'_>) {
    ctx.app.state::<State>().initialized.lock().unwrap().take();
}
pub fn import_package(ctx: &Context<'_>, spec: &Value) -> Result<Value> {
    library(ctx).import_package(spec, &AtomicBool::new(false))
}
fn open_folder(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    ensure!(
        dir.is_absolute()
            && ctx
                .backend
                .view
                .lock()
                .unwrap()
                .games
                .iter()
                .any(|g| g["dir"]
                    .as_str()
                    .is_some_and(|s| path_key(Path::new(s)) == path_key(dir))),
        "无效的游戏目录"
    );
    let rel = ctx.arg(1).as_str().context("无效的组件路径")?;
    let shared = neuralframe_engine::library::moves::vulkan_directory(&ctx.backend.profile);
    let file = match ctx.arg(2).as_str() {
        Some("game") => safe(dir, rel)?,
        Some("shared") if Path::new(rel).parent() == Some(shared.as_path()) => {
            let name = Path::new(rel)
                .file_name()
                .and_then(|n| n.to_str())
                .context("无效的组件路径")?;
            ensure!(
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "reshade32.dll" | "reshade64.dll"
                ),
                "无效的组件路径"
            );
            safe(&shared, name)?
        }
        _ => bail!("无效的组件路径"),
    };
    ensure!(file.is_file(), "文件缺失");
    platform::request(ctx.app, "open", json!(file.parent()))?;
    Ok(json!({"ok":true,"message":""}))
}
fn choose(ctx: &Context<'_>, component: &str) -> Result<Value> {
    let def = &definitions()[component];
    ensure!(
        def.is_object() && def["internal"] != true && def["pinned"] != true,
        "这个内部组件由程序维护"
    );
    let names = |key: &str| {
        def[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| n.as_str().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    let files = names("files");
    ensure!(
        !files.is_empty() || component == "optiscaler",
        "该组件需要通过配套包或组件发布记录入库"
    );
    let choice = platform::request(
        ctx.app,
        "pick",
        json!({"title":"导入组件文件或完整 ZIP 包","properties":["openFile"],
        "filters":[{"name":"组件文件","extensions":["zip","dll","addon64","addon32"]}]}),
    )?;
    let Some(file) = choice["filePaths"][0].as_str().map(Path::new) else {
        return Ok(json!({"ok":false,"cancelled":true}));
    };
    initialize(ctx)?;
    let mut spec = json!({"component":component,"source":"手动导入","trustedAdapter":false});
    let _temp;
    if file
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
    {
        let staging = safe(&ctx.backend.profile, "component-library-v1/imports")?;
        fs::create_dir_all(&staging)?;
        _temp = tempfile::tempdir_in(staging)?;
        archive::unpack(file, _temp.path(), &AtomicBool::new(false))?;
        spec["files"] = archive::map_files(_temp.path(), component, files, names("optionalFiles"))?;
    } else {
        ensure!(files.len() == 1, "该组件需要完整 ZIP 配套包");
        spec["files"] = json!({(files[0].as_str()):file});
    }
    Ok(json!({"ok":true,"package":import_package(ctx,&spec)?}))
}
pub fn selection(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    let data = library(ctx).game_profile(dir)?;
    let mut response = json!({"ok":true,"selected":data["selected"],"policies":data["policies"]});
    if ctx.arg(1) == true {
        let path = safe(dir, storage::transaction::MANIFEST)?;
        let manifest = read_json(&path, Value::Null)?;
        if let Some(revision) = manifest["componentHistory"]
            .as_array()
            .and_then(|a| a.last())
            && let Some(name) = revision["preset"]["name"]
                .as_str()
                .filter(|s| !s.is_empty())
            && let Some(files) = revision["files"].as_array().filter(|a| !a.is_empty())
        {
            response["presetRollback"] =
                json!({"id":revision["id"],"name":name,"files":files.len()});
        }
    }
    Ok(response)
}
pub fn handle(ctx: &Context<'_>) -> Result<Value> {
    let first = ctx.arg(0).as_str().unwrap_or_default();
    let dir = Path::new(first);
    let result = match ctx.channel {
        "library-check"
        | "library-github-token"
        | "library-download"
        | "library-cancel"
        | "component-prepare"
        | "component-cancel-prepare" => transfers::handle(ctx),
        "open-project" => {
            return Ok(json!(project_url(ctx.arg(0)).is_some_and(|url| {
                platform::request(ctx.app, "external", json!(url)).is_ok()
            })));
        }
        "open-component-folder" => open_folder(ctx, dir),
        "library-selection" => {
            let _guard = ctx.backend.wait_for_writes()?;
            ctx.backend
                .read(|s| neuralframe_engine::library::moves::assert_move_complete(s, dir))
                .and_then(|_| selection(ctx, dir))
        }
        "library-components" => catalog::read(ctx),
        "preview-managed-updates" | "apply-managed-updates" => {
            let _writer = ctx.backend.exclusive()?;
            actions::batch(ctx)
        }
        "library-apply" | "library-rollback" => {
            let _writer = ctx.backend.exclusive()?;
            if ctx.channel == "library-apply" {
                actions::apply(ctx, dir)
            } else {
                actions::rollback(ctx, dir)
            }
        }
        "library-save-policies" => {
            let _guard = ctx.backend.exclusive()?;
            catalog::save(ctx, dir)
        }
        "library-check-runtime" => {
            let _guard = ctx.backend.exclusive()?;
            neuralframe_engine::runtime::Cache::new(&library(ctx))
                .require_ids(&[first.to_owned()], &Value::Null)
                .map(|_| json!({"ok":true}))
        }
        "library-clean-cache" | "library-cache-info" => {
            let _writer = ctx.backend.exclusive()?;
            cache_operation(ctx, ctx.arg(0), ctx.channel == "library-clean-cache")
        }
        "library-removal-versions" | "library-remove-versions" => {
            let _writer = ctx.backend.exclusive()?;
            manage_versions(ctx)
        }
        "library-select" => {
            let _writer = ctx.backend.exclusive()?;
            neuralframe_engine::library::moves::assert_move_complete(&ctx.backend.snapshot(), dir)
                .and_then(|_| library(ctx).select(dir, ctx.arg(1)))
                .or_else(|e| {
                    Ok(json!({"ok":false,"code":"errComponentLibrary","message":e.to_string()}))
                })
        }
        "library-import" => {
            let _guard = ctx.backend.exclusive()?;
            choose(ctx, first)
        }
        _ => bail!("未知的组件操作"),
    };
    Ok(result.unwrap_or_else(|e| neuralframe_engine::review::response(&e)))
}

fn cache_context(ctx: &Context<'_>, tracked: bool) -> Result<cache::Context> {
    let state = ctx.backend.snapshot();
    let known =
        neuralframe_engine::history::known_folders(&state, &ctx.backend.view.lock().unwrap().games);
    let games = known
        .iter()
        .map(|row| &row["dir"])
        .chain(state["hidden"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .map(PathBuf::from)
        .collect();
    let opti_versions = state["optiscalerVersion"]
        .as_object()
        .into_iter()
        .flat_map(|s| s.values())
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let tracked = if tracked {
        crate::maintenance::tracked_dirs(ctx)?
    } else {
        vec![]
    };
    Ok(cache::Context {
        games,
        tracked,
        opti_versions,
    })
}
pub fn cache_operation(ctx: &Context<'_>, options: &Value, clean: bool) -> Result<Value> {
    initialize(ctx)?;
    let result = cache::operation(&library(ctx), &cache_context(ctx, true)?, options, clean);
    if clean {
        invalidate(ctx);
    }
    result
}
fn manage_versions(ctx: &Context<'_>) -> Result<Value> {
    initialize(ctx)?;
    let remove = ctx.channel == "library-remove-versions";
    let result = cache::manage(
        &library(ctx),
        &cache_context(ctx, true)?,
        remove.then(|| ctx.arg(0)),
    );
    if remove {
        invalidate(ctx);
    }
    result
}
