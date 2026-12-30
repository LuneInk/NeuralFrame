use super::text;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{mem::size_of, ptr::null_mut};
use tauri::WebviewWindow;
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    UI::{Controls::*, WindowsAndMessaging::*},
};

fn wide(value: &str) -> Vec<u16> {
    value
        .encode_utf16()
        .filter(|&ch| ch != 0)
        .chain([0])
        .collect()
}

/// Preserve each warning's actual cancel/default index. In particular, closing
/// a risk dialog or an unsupported system dialog must never grant consent.
pub fn confirm(window: Option<&WebviewWindow>, options: &Value) -> Result<usize> {
    let title = wide(text(options, "title"));
    let message = wide(text(options, "message"));
    let detail = wide(text(options, "detail"));
    let labels: Vec<_> = options["buttons"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| wide(v.as_str().unwrap_or_default()))
        .collect();
    let buttons: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, label)| TASKDIALOG_BUTTON {
            nButtonID: i as i32 + 100,
            pszButtonText: label.as_ptr(),
        })
        .collect();
    let cancel = options["cancelId"].as_u64().unwrap_or(0) as usize;
    let default = options["defaultId"]
        .as_u64()
        .map(|i| i as usize)
        .unwrap_or(cancel);
    if labels.len() > 8
        || (!labels.is_empty() && (cancel >= labels.len() || default >= labels.len()))
    {
        bail!("Invalid confirmation layout");
    }
    let params = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: window
            .and_then(|w| w.hwnd().ok())
            .map(|h| h.0 as HWND)
            .unwrap_or(null_mut()),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_SIZE_TO_CONTENT,
        pszWindowTitle: title.as_ptr(),
        pszMainInstruction: message.as_ptr(),
        pszContent: detail.as_ptr(),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: if buttons.is_empty() {
            0
        } else {
            100 + default as i32
        },
        ..Default::default()
    };
    let mut result = 0i32;
    // SAFETY: the strings and button storage live until this synchronous call returns.
    let hr = unsafe { TaskDialogIndirect(&params, &mut result, null_mut(), null_mut()) };
    if hr < 0 {
        bail!("Windows 弹窗失败 0x{hr:x}");
    }
    Ok(result
        .checked_sub(100)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|i| *i < buttons.len())
        .unwrap_or(cancel))
}

pub fn menu(win: &WebviewWindow, options: Value) -> Result<Value> {
    let entries = options["entries"].as_array().context("Invalid game menu")?;
    if entries.len() > 40 {
        bail!("Too many menu entries");
    }
    let pos = win.inner_position()?;
    let scale = win.scale_factor()?;
    let window = win.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    win.run_on_main_thread(move || {
        let selection = (|| {
            let hwnd = window.hwnd().ok()?.0 as HWND;
            let rows = options["entries"].as_array()?;
            // SAFETY: only the UI thread uses the native handle, and destroys
            // the created menu after the synchronous popup has closed.
            unsafe {
                let menu = CreatePopupMenu();
                if menu.is_null() {
                    return None;
                }
                let mut pt = POINT::default();
                GetCursorPos(&mut pt);
                if let (Some(x), Some(y)) = (options["x"].as_f64(), options["y"].as_f64()) {
                    pt.x = pos.x.saturating_add((x * scale).round() as i32);
                    pt.y = pos.y.saturating_add((y * scale).round() as i32);
                }
                for (i, row) in rows.iter().enumerate() {
                    let flags = if row["type"] == "separator" {
                        MF_SEPARATOR
                    } else if row["enabled"] == false {
                        MF_STRING | MF_GRAYED
                    } else {
                        MF_STRING
                    };
                    let label = wide(text(row, "label"));
                    AppendMenuW(menu, flags, i + 1, label.as_ptr());
                }
                let selected = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                    pt.x,
                    pt.y,
                    0,
                    hwnd,
                    std::ptr::null(),
                );
                DestroyMenu(menu);
                let index = usize::try_from(selected).ok()?.checked_sub(1)?;
                Some(rows.get(index)?["id"].clone())
            }
        })();
        let _ = tx.send(selection.unwrap_or(Value::Null));
    })?;
    Ok(rx.recv()?)
}
