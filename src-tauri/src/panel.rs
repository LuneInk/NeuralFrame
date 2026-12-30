//! Render the existing compact panel in its own hidden WebView2. The only
//! snapshot/input target is this document, never the desktop or another app.
//! There is no debugging port and the frontend cannot supply method names.
use crate::{desktop, overlay::Overlay};
use anyhow::{Context, Result, bail};
use neuralframe_engine::panel::{MAX_HEIGHT, WIDTH};
use serde_json::{Value, json};
use std::{sync::mpsc, time::Duration};
use tauri::{
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    webview::NewWindowResponse,
};
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
use windows::core::HSTRING;

#[tauri::command]
pub fn panel_event(
    window: WebviewWindow,
    name: String,
    value: Option<Value>,
) -> Result<(), String> {
    if window.label() != "panel" {
        return Err("Invalid panel context".into());
    }
    let value = value.unwrap_or(Value::Null);
    let valid = match name.as_str() {
        "ready" | "paint" => value.is_null(),
        "resize" => value
            .as_u64()
            .is_some_and(|h| (54..=MAX_HEIGHT as u64).contains(&h)),
        "control" => value.is_object() && value.to_string().len() <= 512,
        _ => false,
    };
    if !valid {
        return Err("Invalid panel event".into());
    }
    window.state::<Overlay>().event(&name, value);
    Ok(())
}

type Reply = mpsc::Sender<Result<String, String>>;

// Every COM interface stays on the WebView thread. Only the serialized result
// crosses back to the waiting worker, and an input event never waits.
fn dispatch(
    view: &WebviewWindow,
    method: &'static str,
    params: Value,
    sink: Option<Reply>,
) -> Result<()> {
    if view.label() != "panel" {
        bail!("Invalid render target");
    }
    view.with_webview(move |webview| {
        let method = HSTRING::from(method);
        let args = HSTRING::from(params.to_string());
        let reply = sink.clone();
        let callback =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, data| {
                if let Some(tx) = reply {
                    let _ = tx.send(status.map(|_| data).map_err(|e| e.to_string()));
                }
                Ok(())
            }));
        // SAFETY: the controller and borrowed strings are live for this call,
        // and WebView2 owns the completion callback until the operation ends.
        let result = unsafe {
            webview
                .controller()
                .CoreWebView2()
                .and_then(|browser| browser.CallDevToolsProtocolMethod(&method, &args, &callback))
        };
        if let Err(e) = result
            && let Some(tx) = sink
        {
            let _ = tx.send(Err(e.to_string()));
        }
    })?;
    Ok(())
}

fn call(view: &WebviewWindow, method: &'static str, params: Value) -> Result<Value> {
    let (tx, rx) = mpsc::channel();
    dispatch(view, method, params, Some(tx))?;
    let reply = rx
        .recv_timeout(Duration::from_secs(6))
        .context("Panel operation timed out")?
        .map_err(|e| anyhow::anyhow!("{method}: {e}"))?;
    if reply.len() > 6 * 1024 * 1024 {
        bail!("Invalid panel result");
    }
    Ok(serde_json::from_str(&reply)?)
}

pub fn open(app: &AppHandle) -> Result<Value> {
    if app.get_webview_window("panel").is_some() {
        return Ok(Value::Null);
    }
    let (data_dir, safe_graphics) = desktop::panel_options(app);
    let mut builder =
        WebviewWindowBuilder::new(app, "panel", WebviewUrl::App("overlay-panel.html".into()))
            .title("NeuralFrame Panel")
            .visible(false)
            .skip_taskbar(true)
            .focused(false)
            .decorations(false)
            .resizable(false)
            .inner_size(WIDTH as f64, MAX_HEIGHT as f64)
            .data_directory(data_dir)
            .initialization_script(include_str!("panel.js"))
            .on_navigation(|url| {
                crate::service::trusted(url) && url.path() == "/overlay-panel.html"
            })
            .on_new_window(|_, _| NewWindowResponse::Deny);
    if safe_graphics {
        builder = builder.additional_browser_args("--disable-gpu");
    }
    let view = builder.build()?;
    let setup = (|| -> Result<()> {
        call(
            &view,
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width":WIDTH,"height":MAX_HEIGHT,"deviceScaleFactor":1,"mobile":false
            }),
        )?;
        call(
            &view,
            "Emulation.setDefaultBackgroundColorOverride",
            json!({"color":{"r":0,"g":0,"b":0,"a":0}}),
        )?;
        call(
            &view,
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled":true}),
        )?;
        Ok(())
    })();
    if let Err(err) = setup {
        let _ = view.destroy();
        return Err(err);
    }
    Ok(Value::Null)
}

pub fn capture(app: &AppHandle, args: Value) -> Result<Value> {
    let view = app.get_webview_window("panel").context("Panel closed")?;
    let height = args["height"]
        .as_u64()
        .filter(|h| (54..=MAX_HEIGHT as u64).contains(h))
        .context("Panel height")?;
    // The emulated viewport already covers every permitted panel height.
    // Capturing *beyond* it makes WebView2 briefly shrink the document to
    // 1 × 1 during a snapshot. Input arriving then lands on the HTML root.
    let mut reply = call(
        &view,
        "Page.captureScreenshot",
        json!({
            "format":"png","fromSurface":true,"captureBeyondViewport":false,"optimizeForSpeed":true,
            "clip":{"x":0,"y":0,"width":WIDTH,"height":height,"scale":1}
        }),
    )?;
    if !reply["data"].is_string() {
        bail!("No panel image");
    }
    Ok(reply["data"].take())
}

fn key(name: &str) -> Option<(String, u8)> {
    let (key, code) = match name {
        "Tab" => ("Tab", 9),
        "Left" => ("ArrowLeft", 37),
        "Up" => ("ArrowUp", 38),
        "Right" => ("ArrowRight", 39),
        "Down" => ("ArrowDown", 40),
        "Space" => (" ", 32),
        "Return" => ("Enter", 13),
        "Backspace" => ("Backspace", 8),
        "Delete" => ("Delete", 46),
        "A" => ("a", 65),
        "." => (".", 190),
        "-" => ("-", 189),
        s if s.len() == 1 && s.as_bytes()[0].is_ascii_digit() => (s, s.as_bytes()[0]),
        _ => return None,
    };
    Some((key.to_owned(), code))
}

fn input(view: &WebviewWindow, event: &Value) -> Result<()> {
    let kind = event["type"].as_str().context("Missing input type")?;
    let has = |name| {
        event["modifiers"]
            .as_array()
            .is_some_and(|mods| mods.iter().any(|m| m == name))
    };
    match kind {
        "mouseMove" | "mouseDown" | "mouseUp" | "mouseWheel" => {
            let coord = |name: &str| {
                event[name]
                    .as_i64()
                    .filter(|c| (-8192..=8192).contains(c))
                    .context("Panel position")
            };
            let pressed = has("leftButtonDown");
            let action = match kind {
                "mouseDown" => "mousePressed",
                "mouseUp" => "mouseReleased",
                "mouseWheel" => "mouseWheel",
                _ => "mouseMoved",
            };
            let mut args = json!({"type":action,"x":coord("x")?,"y":coord("y")?,
                "button":if matches!(kind,"mouseDown"|"mouseUp"){"left"}else{"none"},
                "buttons":u8::from(pressed),"clickCount":if matches!(kind,"mouseDown"|"mouseUp"){1}else{0}});
            if kind == "mouseWheel" {
                args["deltaX"] = json!(0);
                args["deltaY"] = json!(-coord("deltaY")?.clamp(-1200, 1200));
            }
            dispatch(view, "Input.dispatchMouseEvent", args, None)
        }
        "keyDown" | "keyUp" | "char" => {
            let name = event["keyCode"].as_str().context("Missing key")?;
            let (key, code) = key(name).context("Unsupported panel key")?;
            if kind == "char" && (key.len() != 1 || !matches!(code, 48..=57 | 189 | 190)) {
                bail!("Invalid panel character");
            }
            let mut args = json!({"type":kind,"key":key,"windowsVirtualKeyCode":code,
                "modifiers":if has("shift"){8}else if has("control"){2}else{0}});
            if kind == "char" {
                args["text"] = json!(key);
            }
            dispatch(view, "Input.dispatchKeyEvent", args, None)
        }
        _ => Ok(()),
    }
}

pub fn deliver(app: &AppHandle, name: &str, value: Value) -> Result<()> {
    let Some(view) = app.get_webview_window("panel") else {
        return Ok(());
    };
    match name {
        "input" => input(&view, &value)?,
        "lab-overlay-status" | "lab-overlay-preferences" => view.emit_to(
            "panel",
            "neuralframe-panel",
            json!({"name":name,"value":value}),
        )?,
        "close" => view.destroy()?,
        _ => bail!("Unsupported panel operation"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_the_existing_panel_key_set() {
        assert_eq!(key("2"), Some(("2".to_string(), 50)));
        assert_eq!(key("Left").unwrap().1, 37);
        for invalid in ["", "F12", "Meta", "9a", "Escape", "1;"] {
            assert!(key(invalid).is_none());
        }
    }
}
