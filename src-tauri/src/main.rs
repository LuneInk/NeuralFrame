#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod artwork;
#[cfg(windows)]
mod backend;
mod commands;
#[cfg(windows)]
mod components;
#[cfg(windows)]
mod deployment;
mod desktop;
#[cfg(windows)]
mod enhanced;
#[cfg(windows)]
mod games;
mod hardware;
#[cfg(windows)]
mod maintenance;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod panel;
mod platform;
#[cfg(windows)]
mod review;
mod service;
#[cfg(windows)]
mod webview2;

use serde_json::Value;
use tauri::{Manager, RunEvent, WebviewWindow};

#[tauri::command]
async fn lab_request(
    window: WebviewWindow,
    channel: String,
    args: Vec<Value>,
    omitted: Option<Vec<usize>>,
) -> Result<Value, String> {
    if window.label() != "main" {
        return Err("不允许的窗口".into());
    }
    if channel == "window" {
        return desktop::action(
            &window,
            args.first().and_then(Value::as_str).unwrap_or_default(),
        )
        .map_err(|err| err.to_string());
    }
    if args.len() > 12
        || omitted.as_ref().is_some_and(|o| {
            o.len() > args.len() || o.iter().any(|&i| !args.get(i).is_some_and(Value::is_null))
        })
    {
        return Err("未知的桌面操作".into());
    }
    let app = window.app_handle().clone();
    let name = channel.clone();
    let ticket = app.state::<service::Requests>().begin(&channel)?;
    let mut result = tauri::async_runtime::spawn_blocking(move || {
        let _ticket = ticket;
        if commands::supports(&name) {
            commands::handle(&app, &name, &args)
        } else {
            direct_request(&app, &name, &args, &omitted.unwrap_or_default())
        }
    })
    .await
    .map_err(|e| e.to_string())??;
    if channel == "boot" {
        result["maximized"] = Value::Bool(window.is_maximized().unwrap_or(false));
    }
    #[cfg(windows)]
    if matches!(
        channel.as_str(),
        "reset" | "reset-with-cache" | "set-safe-graphics" | "set-lang"
    ) {
        window
            .state::<overlay::Overlay>()
            .refresh(window.app_handle());
    }
    Ok(result)
}

#[cfg(windows)]
use backend::handle as direct_request;
#[cfg(not(windows))]
fn direct_request(
    _: &tauri::AppHandle,
    _: &str,
    _: &[Value],
    _: &[usize],
) -> Result<Value, String> {
    Err("Unsupported platform".into())
}

fn main() {
    let builder = tauri::Builder::default();
    #[cfg(windows)]
    let builder = {
        let Some(runtime) = webview2::prepare() else {
            return;
        };
        builder.manage(runtime)
    };
    let app = builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            desktop::show(app)
        }))
        .manage(service::Requests::default())
        .manage(artwork::Artwork::default())
        .register_asynchronous_uri_scheme_protocol("nf-art", |context, request, responder| {
            let app = context.app_handle().clone();
            let path = if context.webview_label() == "main" && request.method() == "GET" {
                request.uri().path().to_owned()
            } else {
                String::new()
            };
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(app.state::<artwork::Artwork>().respond(&path));
            });
        })
        .setup(|app| {
            if let Err(e) = desktop::run(app.handle()) {
                desktop::report_setup(&e);
                return Err(e.into());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            lab_request,
            #[cfg(windows)]
            panel::panel_event
        ])
        .build(tauri::generate_context!())
        .expect("NeuralFrame");
    app.run(|app, event| {
        if let RunEvent::ExitRequested { api, .. } = event
            && !desktop::is_exiting(app)
        {
            api.prevent_exit();
            desktop::quit(app);
        }
    });
}
