//! The only caller is the main WebView. Tokens live on its Backend, stay
//! bound to directory and mode, and never accept report text on save.
use super::*;
use crate::backend::PACKAGE;
use neuralframe_engine::{
    components::now,
    hardware,
    library::inspection::scan_game,
    maintenance::diagnostics::{self, Report},
    storage::{restore::has_pending_recovery, transaction::Transaction},
};
use tauri::Manager;

fn invalid(ctx: &Context<'_>) -> Value {
    json!({"ok":false,"message":ctx.text("诊断预览已失效，请重新打开。","Reopen diagnostics to refresh the preview.")})
}
fn cancelled() -> Value {
    json!({"ok":false,"cancelled":true})
}
fn environment(ctx: &Context<'_>) -> Value {
    crate::hardware::desktop(ctx.app, "get-environment", &[])
        .and_then(Result::ok)
        .unwrap_or_default()
}
fn share(ctx: &Context<'_>, dir: &Path) -> Result<Report> {
    let snapshot = environment(ctx);
    let manifest = Transaction::begin_restore(dir, true)
        .ok()
        .and_then(|tx| tx.active_manifest().ok().flatten());
    let input = json!({
        "version":PACKAGE["version"],"platform":"win32",
        "snapshot":snapshot,"manifest":manifest,
        "failure":ctx.backend.sessions.last_failure(dir),
        "recoveryPending":has_pending_recovery(dir)
    });
    Ok(Report {
        text: diagnostics::summary(&input, &now())?,
        count: 0,
    })
}
fn full(ctx: &Context<'_>, dir: &Path, activity: &Value, preview: bool) -> Result<Option<Report>> {
    let scan = scan_game(dir, None);
    let exe = scan["chosen"]["path"]
        .as_str()
        .and_then(|p| Path::new(p).parent());
    let approved = diagnostics::sources(dir, exe, &ctx.backend.profile);
    let list = if approved.is_empty() {
        ctx.text(
            "尚未找到此游戏的日志文件。",
            "No log files were found for this game yet.",
        )
    } else {
        approved
            .iter()
            .map(|r| format!("• {}  ({} KB)", r.file.display(), r.bytes.div_ceil(1024)))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let note=ctx.text("还将包含应用版本、Windows 与图形调度状态、显卡和驱动、运行库、本次会话中该游戏最近的部署异常文件名、游戏路径和活动日志。分享前请检查内容。",
        "Includes app version, Windows and GPU scheduling, adapters and drivers, runtimes, recent deployment issues for this game in this session (file names), game paths and activity log. Review before sharing.");
    let approve = if preview {
        ctx.text("预览完整报告", "Preview full report")
    } else {
        ctx.text("选择保存位置", "Choose where to save")
    };
    let choice = platform::request(
        ctx.app,
        "confirm",
        json!({
            "type":"question","title":ctx.text("保存诊断报告","Save diagnostics"),
            "message":ctx.text("将以下日志合并为一份诊断文件","These logs will be included in one report"),
            "detail":format!("{list}\n\n{note}"),"buttons":[ctx.text("取消","Cancel"),approve],
            "defaultId":0,"cancelId":0
        }),
    )?;
    if choice["response"] != 1 {
        return Ok(None);
    }
    let snapshot = environment(ctx);
    let gpu = if snapshot["adapters"].as_array().is_none_or(Vec::is_empty) {
        hardware::diagnostic_drivers()
    } else {
        None
    };
    let platform = snapshot["build"]
        .as_u64()
        .or_else(|| hardware::windows_build().map(u64::from))
        .map_or_else(|| "win32".to_owned(), |build| format!("win32 10.0.{build}"));
    let mut facts = json!({"app":PACKAGE["version"],"platform":platform});
    let fields =
        diagnostics::environment_facts(&snapshot, &ctx.backend.sessions.last_failure(dir))?;
    facts
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    facts["gpu"] = json!(gpu);
    facts["game"] = json!(dir.file_name().and_then(|s| s.to_str()));
    facts["game folder"] = json!(dir);
    facts["executable folder"] = json!(exe);
    facts["activity"] = json!(
        activity
            .as_str()
            .filter(|s| s.encode_utf16().count() <= 512 * 1024)
    );
    let (text, sources) = diagnostics::report(
        dir,
        exe,
        &ctx.backend.profile,
        &facts,
        &now(),
        Some(&approved),
    )?;
    Ok(Some(Report {
        text,
        count: sources.len(),
    }))
}
fn preview(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    let mode = if ctx.has(1) {
        ctx.arg(1).as_str().unwrap_or_default()
    } else {
        "share"
    };
    let report = match mode {
        "share" => share(ctx, dir)?,
        "full" => match full(ctx, dir, ctx.arg(2), true)? {
            Some(report) => report,
            None => return Ok(cancelled()),
        },
        _ => return Ok(invalid(ctx)),
    };
    if ctx.app.get_webview_window("main").is_none() {
        return Ok(invalid(ctx));
    }
    let previews = &ctx.backend.maintenance.previews;
    let result = previews.remember(dir, mode, report);
    let token = result["shareToken"].as_str().unwrap().to_string();
    let owner = std::sync::Arc::downgrade(previews);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(diagnostics::TTL).await;
        if let Some(queue) = owner.upgrade() {
            queue.discard(&token);
        }
    });
    Ok(result)
}
fn save(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    let mode = ctx.arg(2).as_str().unwrap_or_default();
    let token = ctx.arg(3).as_str().unwrap_or_default();
    let mut legacy = None;
    let lease = if matches!(mode, "full" | "share") {
        let Some(lease) = ctx.backend.maintenance.previews.claim(dir, mode, token) else {
            return Ok(invalid(ctx));
        };
        Some(lease)
    } else if !ctx.has(2) && !ctx.has(3) {
        legacy = full(ctx, dir, ctx.arg(1), false)?;
        if legacy.is_none() {
            return Ok(cancelled());
        }
        None
    } else {
        return Ok(invalid(ctx));
    };
    let stamp = now()[..19].replace(':', "-");
    let kind = if mode == "share" {
        "summary"
    } else {
        "diagnostics"
    };
    let dest = dirs::document_dir()
        .unwrap_or_else(|| ctx.backend.profile.clone())
        .join(format!("NeuralFrame-{kind}-{stamp}.txt"));
    let result = platform::request(
        ctx.app,
        "save",
        json!({
            "title":ctx.text("保存诊断报告","Save diagnostics"),"defaultPath":dest,
            "filters":[{"name":"Text","extensions":["txt"]}]
        }),
    )?;
    let Some(file) = result["filePath"]
        .as_str()
        .filter(|p| !p.is_empty() && result["canceled"] != true)
        .map(Path::new)
    else {
        return Ok(cancelled());
    };
    if ctx.app.get_webview_window("main").is_none() {
        return Ok(invalid(ctx));
    }
    let count = if let Some(lease) = lease {
        let Some(count) = lease.publish(file)? else {
            return Ok(invalid(ctx));
        };
        count
    } else if let Some(report) = legacy {
        report.save(file)?;
        report.count
    } else {
        return Ok(invalid(ctx));
    };
    Ok(json!({"ok":true,"file":file,"count":count}))
}
fn request(ctx: &Context<'_>) -> Result<Value> {
    if ctx.channel == "discard-diagnostics-preview" {
        return Ok(json!(
            ctx.backend
                .maintenance
                .previews
                .discard(ctx.arg(0).as_str().unwrap_or_default())
        ));
    }
    let dir = path(ctx.arg(0));
    if !dir.is_absolute() || dir.as_os_str().to_string_lossy().contains('\0') {
        return Ok(invalid(ctx));
    }
    match ctx.channel {
        "preview-diagnostics" => preview(ctx, dir),
        "save-diagnostics" => save(ctx, dir),
        _ => Ok(invalid(ctx)),
    }
}
pub(super) fn handle(ctx: &Context<'_>) -> Value {
    request(ctx).unwrap_or_else(|e| json!({"ok":false,"message":e.to_string()}))
}
