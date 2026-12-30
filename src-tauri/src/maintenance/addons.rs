use super::*;
use neuralframe_engine::maintenance::addons;

fn library(ctx: &Context<'_>) -> Vec<Value> {
    let mut dirs = vec![ctx.backend.resources.join("addons")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.join("addons"));
    }
    addons::library(
        &ctx.backend.snapshot(),
        &crate::components::payload(ctx),
        &dirs,
    )
}
fn export(ctx: &Context<'_>) -> Result<Value> {
    let Some(bits @ (32 | 64)) = ctx.arg(0).as_u64() else {
        return Ok(json!({"ok":false,"message":"无效的插件位数。"}));
    };
    let name = format!("dlss5-zh-cn.addon{bits}");
    let default = dirs::download_dir()
        .unwrap_or_else(|| ctx.backend.profile.clone())
        .join(&name);
    let result = platform::request(
        ctx.app,
        "save",
        json!({
            "title":ctx.text("保存 F7 插件文件","Save F7 add-on"),
            "defaultPath":default,
            "filters":[{"name":"ReShade add-on","extensions":[format!("addon{bits}")]}]
        }),
    )?;
    let Some(output) = result["filePath"]
        .as_str()
        .filter(|p| !p.is_empty() && result["canceled"] != true)
    else {
        return Ok(json!({"ok":false,"cancelled":true}));
    };
    addons::export_monitor(
        &crate::components::library(ctx).bundled,
        bits,
        Path::new(output),
    )?;
    Ok(json!({"ok":true}))
}
pub(super) fn handle(ctx: &Context<'_>) -> Result<Value> {
    let arg = ctx.arg(0);
    let file = Path::new(arg.as_str().unwrap_or_default());
    Ok(match ctx.channel {
        "addons" => json!(library(ctx)),
        "save-monitor-addon" => {
            export(ctx).unwrap_or_else(|err| json!({"ok":false,"message":err.to_string()}))
        }
        "addon-pick" => {
            let result = platform::request(
                ctx.app,
                "pick",
                json!({
                    "title":ctx.text("添加附加组件","Add an add-on build"),
                    "filters":[{"name":"ReShade add-on","extensions":["addon64","addon"]}],
                    "properties":["openFile"]
                }),
            )?;
            let Some(file) = result["filePaths"][0]
                .as_str()
                .filter(|_| result["canceled"] != true)
            else {
                return Ok(Value::Null);
            };
            addons::pick(Path::new(file))
        }
        "addon-toggle" => {
            let enabled = ctx.arg(1) == true;
            let rows = if enabled { library(ctx) } else { vec![] };
            ctx.backend
                .mutate(|state| Ok(addons::toggle(state, file, enabled, &rows)))
                .unwrap_or_else(|_| json!({"ok":false,"message":"Could not save add-on settings"}))
        }
        "addon-save" => {
            addons::validate(arg)?;
            json!(ctx.backend.mutate(|state| addons::save(state, arg)).is_ok())
        }
        "addon-remove" => json!(
            ctx.backend
                .mutate(|state| {
                    addons::remove(state, file);
                    Ok(())
                })
                .is_ok()
        ),
        _ => anyhow::bail!("Unknown add-on request"),
    })
}
