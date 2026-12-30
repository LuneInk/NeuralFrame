//! Confirmation dialogs run outside the shared game writer. Once accepted,
//! lock and resolve the entry again before touching a game or its receipts.
use super::*;
use anyhow::{anyhow, bail, ensure};
use neuralframe_engine::{maintenance::overlay::Library, review::Review};

fn directory(ctx: &Context<'_>) -> PathBuf {
    ctx.backend.resources.join("overlay")
}
pub(super) fn library(ctx: &Context<'_>) -> Library {
    let mut forbidden = vec![ctx.backend.resources.clone()];
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        forbidden.push(dir.to_owned());
    }
    Library::new(
        &ctx.backend.profile,
        &directory(ctx).join("dlss5-lab-overlay.addon64"),
        &forbidden,
    )
}
fn pick(ctx: &Context<'_>, exe: bool) -> Result<Option<PathBuf>> {
    let (title, name, extensions) = if exe {
        (
            ctx.text(
                "选择已关闭且支持 ReShade 插件的离线测试游戏",
                "Select a CLOSED offline test game with ReShade add-on support",
            ),
            ctx.text("Windows 游戏可执行文件", "Windows game executable"),
            vec!["exe"],
        )
    } else {
        (
            ctx.text("添加自定义 ReShade 叠加层", "Add a custom ReShade overlay"),
            ctx.text("ReShade 原生插件", "ReShade native add-ons"),
            vec!["addon64", "addon32"],
        )
    };
    let result = platform::request(
        ctx.app,
        "pick",
        json!({"title":title,"properties":["openFile"],"filters":[{"name":name,"extensions":extensions}]}),
    )?;
    Ok(result["filePaths"][0]
        .as_str()
        .filter(|p| !p.is_empty() && result["canceled"] != true)
        .map(PathBuf::from))
}
fn confirm(ctx: &Context<'_>, mut options: Value, ok: String) -> Result<bool> {
    options["buttons"] = json!([ctx.text("取消", "Cancel"), ok]);
    options["defaultId"] = json!(0);
    options["cancelId"] = json!(0);
    Ok(platform::request(ctx.app, "confirm", options)?["response"] == 1)
}
fn add(ctx: &Context<'_>, lib: &Library) -> Result<Value> {
    let Some(source) = pick(ctx, false)? else {
        return Ok(Value::Null);
    };
    if !confirm(
        ctx,
        json!({"type":"warning",
            "title":ctx.text("原生插件 — 请确认来源可信","Native add-on — trusted developers only"),
            "message":ctx.text("此文件包含原生代码。游戏加载 ReShade 插件后，插件可以访问你的文件。","This file contains native code. A ReShade add-on can access your files when loaded by a game."),
            "detail":ctx.text("在这里添加只会保存副本，不会执行插件。校验值一致不代表文件安全。","Adding it here only stores a copy; it is not executed here. A checksum does not certify that the file is safe.")
        }),
        ctx.text("添加可信文件", "Add trusted file"),
    )? {
        return Ok(Value::Null);
    }
    let _writer = ctx.backend.exclusive()?;
    lib.add(&source)
}
fn remove(ctx: &Context<'_>, lib: &Library, id: &str) -> Result<Value> {
    ensure!(id != "builtin", "The built-in overlay cannot be deleted.");
    let state = lib.list()?;
    let name = state["overlays"]
        .as_array()
        .and_then(|entries| entries.iter().find(|r| r["id"] == id))
        .and_then(|e| e["name"].as_str())
        .ok_or_else(|| anyhow!("Invalid overlay ID."))?;
    if !confirm(
        ctx,
        json!({"type":"question",
            "message":ctx.text(&format!("移除 {name}？"),&format!("Remove {name}?")),
            "detail":ctx.text("保留你导入时使用的原始文件。","Your original imported file is kept.")
        }),
        ctx.text("移除", "Remove"),
    )? {
        return Ok(Value::Null);
    }
    let _writer = ctx.backend.exclusive()?;
    lib.remove(id)?;
    Ok(json!(true))
}
fn install(ctx: &Context<'_>, lib: &Library, id: &str) -> Result<Value> {
    let entry = lib.resolve(id)?;
    ensure!(
        entry["ready"] == true,
        "Build the experimental add-on first (see Developer files)."
    );
    let Some(exe) = pick(ctx, true)? else {
        return Ok(Value::Null);
    };
    let panel = if entry["builtin"] == true {
        ctx.text("使用内置面板时请保持 NeuralFrame 运行。面板会连接受支持的 RenoDX 和 Feeder 构建，更改的设置由 RenoDX 保存。",
            "Keep NeuralFrame open to use the built-in panel. It connects to supported RenoDX and Feeder builds. RenoDX saves the settings you change.")
    } else {
        ctx.text(
            "此外部插件使用自己的控制面板。",
            "This external add-on provides its own controls.",
        )
    };
    let copy=ctx.text("只会在此可执行文件旁复制一个名称独立的叠加层插件，不替换现有 DLL 或配置文件，不修改 Vulkan 注册表。请避免用于联网或带反作弊的游戏。",
        "Only a uniquely named overlay add-on is copied next to this executable. No existing DLLs or configuration files are replaced by installation. No Vulkan registry changes. Avoid online / anti-cheat games.");
    if !confirm(
        ctx,
        json!({"type":"warning",
            "title":ctx.text("叠加层测试（此操作仅安装叠加层）","Overlay test — not a DLSS installation"),
            "message":ctx.text("请确认游戏已关闭，并已安装支持插件的 ReShade。","Confirm that the game is closed and uses ReShade with add-on support."),
            "detail":format!("{}\n\n{copy}\n\n{panel}",exe.display())
        }),
        ctx.text("安装测试叠加层", "Install test overlay"),
    )? {
        return Ok(Value::Null);
    }
    let _writer = ctx.backend.exclusive()?;
    let dir = exe
        .parent()
        .ok_or_else(|| anyhow!("Invalid installation directory."))?;
    Review::new(&ctx.backend.profile).assert_unlocked_within(dir)?;
    lib.install(id, &exe)
}
fn uninstall(ctx: &Context<'_>, lib: &Library, id: &str) -> Result<Value> {
    if !confirm(
        ctx,
        json!({"type":"question",
            "message":ctx.text("测试游戏已关闭吗？","Is the test game closed?"),
            "detail":ctx.text("仅移除本软件复制且未被修改的叠加层文件，保留 ReShade、DLSS、预设和所有原始文件。","Remove only the unchanged overlay this app copied. Keep ReShade, DLSS, presets, and every original file.")
        }),
        ctx.text("移除测试叠加层", "Remove test overlay"),
    )? {
        return Ok(Value::Null);
    }
    let _writer = ctx.backend.exclusive()?;
    let record = lib.installation(id)?;
    let dir = record["directory"]
        .as_str()
        .ok_or_else(|| anyhow!("Invalid installation record."))?;
    Review::new(&ctx.backend.profile).assert_unlocked_within(Path::new(dir))?;
    lib.uninstall(id)?;
    Ok(json!(true))
}
fn run(ctx: &Context<'_>) -> Result<Value> {
    let lib = library(ctx);
    let id = ctx.arg(0).as_str().unwrap_or_default();
    match ctx.channel {
        "overlay-list" => lib.list(),
        "overlay-add" => add(ctx, &lib),
        "overlay-remove" => remove(ctx, &lib, id),
        "overlay-install" => install(ctx, &lib, id),
        "overlay-uninstall" => uninstall(ctx, &lib, id),
        "overlay-source" => {
            platform::request(ctx.app, "open", json!(directory(ctx)))?;
            Ok(Value::Null)
        }
        _ => bail!("Unknown overlay request"),
    }
}
pub(super) fn handle(ctx: &Context<'_>) -> Value {
    match run(ctx) {
        Ok(value) => json!({"ok":true,"value":value}),
        Err(err) if err.to_string() == "errJobBusy" => json!({"ok":false,"error":ctx.text(
            "另一项操作正在进行，请稍后重试。",
            "Another operation is in progress. Try again shortly."
        )}),
        Err(err) => json!({"ok":false,"error":err.to_string()}),
    }
}
