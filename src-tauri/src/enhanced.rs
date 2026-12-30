//! Enhanced graphics operations. All file and hardware work runs on the
//! blocking command pool and the selected profile is owned by the backend.
use crate::{
    backend::{Backend, Context},
    components,
    hardware::cached_hardware,
    platform,
};
use anyhow::{Result, bail};
use neuralframe_engine::{
    hardware::{models, runtime},
    library::moves::assert_move_complete,
    review::Review,
};
use serde_json::{Value, json};
use std::path::Path;

fn status(ctx: &Context<'_>, dir: &Path) -> Result<Value> {
    let profile = ctx.arg(1);
    let mut options = crate::games::inspect_options(ctx, profile);
    let scan = crate::games::inspect_for_ui(ctx, dir, profile, ctx.arg(2))?;
    options["detectedHardware"] = cached_hardware(false);
    neuralframe_engine::hardware::enhanced::status(dir, &scan, &options)
}

fn status_response(dir: &Path, result: Result<Value>) -> Value {
    match result {
        Ok(value) => crate::hardware::attach(dir, value),
        Err(error) if error.to_string() == "SELECTION_SUPERSEDED" => {
            json!({"ok":false,"cancelled":true})
        }
        Err(error) => json!({"ok":false,"message":error.to_string()}),
    }
}

fn runtime_response(backend: &Backend, dir: &Path, result: Result<Value>) -> Value {
    let mut result = match result {
        Ok(value) => value,
        Err(error) => return json!({"ok":false,"message":error.to_string()}),
    };
    if result["processState"] != "running" {
        return result;
    }
    // A moved game can already run before its component record reaches the
    // destination. Preserve the readings, but mark their application boundary
    // unknown until the move finishes and the record is readable.
    let applied = backend
        .read(|state| assert_move_complete(state, dir))
        .and_then(|()| Review::new(&backend.profile).last_application(dir));
    match applied {
        Ok(value) if value.is_object() => result["lastApplied"] = value,
        Ok(_) => (),
        Err(cause) => {
            result["lastApplied"] = json!({"at":""});
            if let Some(list) = result["warnings"].as_array_mut() {
                list.push(cause.to_string().into());
            } else {
                result["warnings"] = json!([cause.to_string()]);
            }
        }
    }
    result
}

pub const CHANNELS: &[&str] = &[
    "component-runtime",
    "reshade-early-load",
    "enhanced-status",
    "enhanced-apply",
    "enhanced-models",
    "enhanced-import-model",
    "driver-neural-fault",
];

fn import_model(ctx: &Context<'_>) -> Result<Value> {
    let meta = ctx.arg(1);
    let pick;
    let source = if let Some(file) = ctx.arg(0).as_str().filter(|p| !p.is_empty()) {
        file
    } else {
        let title = if let Some(id) = meta["expectedModelId"].as_str().filter(|s| !s.is_empty()) {
            ctx.text(
                &format!("为 {id} 选择 nvngx_dlssnr.dll"),
                &format!("Choose nvngx_dlssnr.dll for {id}"),
            )
        } else {
            ctx.text(
                "选择模型文件 nvngx_dlssnr.dll",
                "Choose the model file nvngx_dlssnr.dll",
            )
        };
        pick = platform::request(
            ctx.app,
            "pick",
            json!({"title":title,
            "filters":[{"name":"DLSS 5 Neural Rendering DLL","extensions":["dll"]}],"properties":["openFile"]}),
        )?;
        let Some(file) = pick["filePaths"][0]
            .as_str()
            .filter(|_| pick["canceled"] != true)
        else {
            return Ok(json!({"ok":false,"cancelled":true}));
        };
        file
    };
    let mut record = match models::import(Path::new(source), &ctx.backend.profile, meta) {
        Ok(record) => record,
        Err(error) => {
            return Ok(
                json!({"ok":false,"code":error.code,"message":error.message,"details":error.details}),
            );
        }
    };
    let spec = json!({"component":"dlss-nr","version":record["version"],
        "files":{"nvngx_dlssnr.dll":record["filePath"]},"source":"手动导入"});
    if let Err(error) = components::import_package(ctx, &spec) {
        return Ok(
            json!({"ok":false,"code":"errComponentLibrary","message":error.to_string(),"details":null}),
        );
    }
    let hardware = cached_hardware(false);
    record["compatibility"] = models::compatibility(
        &record,
        hardware["gpu"]["name"].as_str().unwrap_or_default(),
    );
    Ok(json!({"ok":true,"model":record}))
}

pub fn handle(ctx: &Context<'_>) -> Result<Value> {
    let profile = &ctx.backend.profile;
    match ctx.channel {
        "component-runtime" => {
            let dir = Path::new(ctx.arg(0).as_str().unwrap_or_default());
            Ok(runtime_response(ctx.backend, dir, runtime::inspect(dir)))
        }
        "reshade-early-load" => {
            let _write = ctx.backend.exclusive()?;
            let Some(dir) = ctx
                .arg(0)
                .as_str()
                .map(Path::new)
                .filter(|d| d.is_absolute())
            else {
                return Ok(json!({"ok":false,"message":"无效的游戏目录"}));
            };
            crate::review::run(
                ctx,
                dir,
                &json!({"kind":"reshade-early-load"}),
                ctx.arg(1),
                |_, tx| neuralframe_engine::library::foreign::apply_early_load(tx),
            )
        }
        "enhanced-status" => {
            let Some(dir) = ctx
                .arg(0)
                .as_str()
                .map(Path::new)
                .filter(|d| d.is_absolute())
            else {
                return Ok(json!({"ok":false,"message":"无效的游戏目录"}));
            };
            Ok(status_response(dir, status(ctx, dir)))
        }
        "enhanced-apply" => {
            let _write = ctx.backend.exclusive()?;
            let Some(dir) = ctx
                .arg(0)
                .as_str()
                .map(Path::new)
                .filter(|d| d.is_absolute())
            else {
                return Ok(json!({"ok":false,"message":"无效的游戏目录"}));
            };
            let prepared = components::resolve_config(ctx, dir, ctx.arg(1))?;
            if prepared["ok"] != true {
                return Ok(prepared);
            }
            crate::review::managed(
                ctx,
                dir,
                &json!({"kind":"enhanced","config":prepared["config"]}),
                ctx.arg(2),
                &prepared["policyPatch"],
                |config, tx| crate::deployment::combined(ctx, tx, config),
            )
        }
        "driver-neural-fault" => Ok(neuralframe_engine::hardware::driver_neural_fault(
            &ctx.backend.snapshot()["driverAcknowledged"],
        )),
        "enhanced-import-model" => {
            let _write = ctx.backend.exclusive()?;
            Ok(import_model(ctx).unwrap_or_else(|error|json!({"ok":false,"code":"errInvalidNeuralModel","message":error.to_string(),"details":null})))
        }
        "enhanced-models" => {
            let result = models::describe(
                profile,
                &components::payload(ctx),
                &cached_hardware(false)["gpu"],
                ctx.arg(0),
            );
            Ok(result.unwrap_or_else(|error| json!({"ok":false,"message":error.message})))
        }
        _ => bail!("未知的增强图形操作"),
    }
}

#[cfg(test)]
mod tests;
