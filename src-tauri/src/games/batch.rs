use super::{Context, Result, Value, absolute, anyhow, json, library, platform, storage};
use crate::backend::Backend;
use library::report::{self, Batch};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::Manager;

const PROGRESS: &str = "batch-scan-progress";
static TASK: Mutex<Option<Batch>> = Mutex::new(None);

fn task() -> MutexGuard<'static, Option<Batch>> {
    TASK.lock().unwrap_or_else(|e| e.into_inner())
}

fn finish(ctx: &Context<'_>, task: &mut Batch, failed: bool) -> Result<()> {
    if let Some(payload) = task.finish(failed)? {
        ctx.emit(PROGRESS, payload);
    }
    Ok(())
}

fn run(ctx: &Context<'_>, id: &str, games: Vec<(String, PathBuf)>) -> Result<()> {
    let hardware = crate::hardware::cached_hardware(false);
    let state = ctx.backend.snapshot();
    for (name, dir) in games {
        {
            let mut active = task();
            let Some(batch) = active.as_mut().filter(|t| t.is_running(id)) else {
                return Ok(());
            };
            let Some(event) = batch.begin(&name) else {
                break;
            };
            ctx.emit(PROGRESS, event);
        }
        let row=super::reads::background(|| report::scan_game(&dir,&name,&ctx.backend.profile,&state,&hardware)).or_else(|_|{
            report::row(&json!({"name":name,"status":"error","message":"扫描失败，请在游戏详情中重新检测。"}))
        })?;
        let mut active = task();
        let Some(batch) = active.as_mut().filter(|t| t.is_running(id)) else {
            return Ok(());
        };
        ctx.emit(PROGRESS, batch.append(row, &dir));
    }
    if let Some(batch) = task().as_mut().filter(|t| t.is_running(id)) {
        finish(ctx, batch, false)?;
    }
    Ok(())
}

fn select(ctx: &Context<'_>, dirs: &[Value]) -> Option<Vec<(String, PathBuf)>> {
    let view = ctx.backend.view.lock().unwrap_or_else(|e| e.into_inner());
    let known: HashMap<_, _> = view
        .games
        .iter()
        .filter_map(|game| {
            let dir = absolute(&game["dir"])?;
            Some((
                library::preference_key(dir, None),
                (game["name"].as_str()?, dir),
            ))
        })
        .collect();
    let mut seen = HashSet::new();
    let mut games = Vec::new();
    for dir in dirs {
        let key = library::preference_key(absolute(dir)?, None);
        let (name, dir) = *known.get(&key)?;
        if seen.insert(key) {
            games.push((name.to_owned(), dir.to_owned()));
        }
    }
    Some(games)
}

fn start(ctx: &Context<'_>) -> Result<Value> {
    let Some(dirs) = ctx.arg(0).as_array().filter(|v| v.len() <= report::LIMIT) else {
        return Ok(json!({"ok":false,"message":"批量扫描最多支持 500 个游戏"}));
    };
    let Some(games) = select(ctx, dirs) else {
        return Ok(json!({"ok":false,"message":"游戏库已变化，请刷新后重新扫描"}));
    };
    let mut active = task();
    if let Some(previous) = active.as_mut() {
        previous.stop();
        finish(ctx, previous, false)?;
    }
    let batch = active.insert(Batch::new(games.len()));
    if games.is_empty() {
        finish(ctx, batch, false)?;
    } else {
        let id = batch.id.clone();
        let app = ctx.app.clone();
        tauri::async_runtime::spawn(async move {
            let worker = app.clone();
            let key = id.clone();
            let result = tauri::async_runtime::spawn_blocking(move || {
                let backend = worker.state::<Backend>();
                let ctx = Context {
                    app: &worker,
                    backend: &backend,
                    channel: "games-batch-scan",
                    args: &[],
                    omitted: &[],
                };
                run(&ctx, &key, games)
            })
            .await;
            if !matches!(result, Ok(Ok(())))
                && let Some(batch) = task().as_mut().filter(|t| t.is_running(&id))
            {
                let backend = app.state::<Backend>();
                let ctx = Context {
                    app: &app,
                    backend: &backend,
                    channel: "games-batch-scan",
                    args: &[],
                    omitted: &[],
                };
                let _ = finish(&ctx, batch, true);
            }
        });
    }
    Ok(json!({"ok":true,"task":batch}))
}

fn export(ctx: &Context<'_>) -> Result<Value> {
    let report = report::parse(ctx.arg(0))?;
    let csv = ctx.arg(1) == "csv";
    let ext = if csv { "csv" } else { "json" };
    let at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let default = dirs::document_dir()
        .unwrap_or_else(|| ctx.backend.profile.clone())
        .join(format!("NeuralFrame-compatibility-{at}.{ext}"));
    let picked = platform::request(
        ctx.app,
        "save",
        json!({
            "title":ctx.text("导出只读兼容性报告","Export read-only compatibility report"),
            "defaultPath":default,"filters":[{"name":ext.to_ascii_uppercase(),"extensions":[ext]}]
        }),
    )?;
    let Some(file) = picked["filePath"]
        .as_str()
        .filter(|path| !path.is_empty() && picked["canceled"] != true)
    else {
        return Ok(json!({"ok":false,"cancelled":true}));
    };
    let data = if csv {
        report::csv(&report)
    } else {
        serde_json::to_string_pretty(&report)? + "\n"
    };
    storage::atomic_write(Path::new(file), data.as_bytes(), true)?;
    Ok(json!({"ok":true,"file":file}))
}

pub(super) fn handle(ctx: &Context<'_>) -> Result<Value> {
    match ctx.channel {
        "games-batch-scan" => start(ctx),
        "games-batch-scan-state" => Ok(json!({"ok":true,"task":task().as_ref()})),
        "games-batch-scan-stop" => {
            let id = ctx.arg(0).as_str().unwrap_or_default();
            if let Some(batch) = task().as_mut().filter(|b| b.is_running(id)) {
                batch.stop();
                Ok(json!({"ok":true,"stopping":true}))
            } else {
                Ok(json!({"ok":false,"message":"没有正在运行的批量扫描"}))
            }
        }
        "games-export-scan" => {
            Ok(export(ctx).unwrap_or_else(|e| json!({"ok":false,"message":e.to_string()})))
        }
        _ => Err(anyhow!("unknown batch operation")),
    }
}
