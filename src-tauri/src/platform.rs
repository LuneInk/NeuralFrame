use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::path::Path;
use tauri::{AppHandle, Manager, WebviewWindow};

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub(crate) use win::confirm;

pub fn error(title: &str, message: &str) {
    eprintln!("{title}: {message}");
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(message)
        .set_level(rfd::MessageLevel::Error)
        .show();
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn file_dialog(window: Option<&WebviewWindow>, value: &Value, save: bool) -> Value {
    let mut dialog = rfd::FileDialog::new().set_title(text(value, "title"));
    if let Some(win) = window {
        dialog = dialog.set_parent(win);
    }
    if let Some(filters) = value["filters"].as_array() {
        for item in filters {
            let exts: Vec<_> = item["extensions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            if !exts.is_empty() {
                dialog = dialog.add_filter(text(item, "name"), &exts);
            }
        }
    }
    let initial = Path::new(text(value, "defaultPath"));
    if initial.is_dir() {
        dialog = dialog.set_directory(initial);
    } else if let Some(name) = initial.file_name().and_then(|n| n.to_str()) {
        if let Some(parent) = initial.parent().filter(|p| p.is_dir()) {
            dialog = dialog.set_directory(parent);
        }
        dialog = dialog.set_file_name(name);
    }
    if save {
        let file = dialog.save_file();
        return json!({"canceled":file.is_none(),"filePath":file});
    }
    let has = |name: &str| {
        value["properties"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v == name))
    };
    let files = match (has("openDirectory"), has("multiSelections")) {
        (true, true) => dialog.pick_folders(),
        (true, false) => dialog.pick_folder().map(|p| vec![p]),
        (false, true) => dialog.pick_files(),
        _ => dialog.pick_file().map(|p| vec![p]),
    }
    .unwrap_or_default();
    json!({"canceled":files.is_empty(),"filePaths":files})
}

fn external_allowed(target: &str) -> bool {
    if matches!(
        target,
        "ms-settings:display-advancedgraphics-default" | "ms-settings:display-advancedgraphics"
    ) {
        return cfg!(windows);
    }
    if let Some(id) = target.strip_prefix("steam://rungameid/") {
        return !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit());
    }
    url::Url::parse(target).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
    })
}

pub fn request(app: &AppHandle, operation: &str, value: Value) -> Result<Value> {
    let win = app.get_webview_window("main");
    match operation {
        "pick" | "save" => Ok(file_dialog(win.as_ref(), &value, operation == "save")),
        "confirm" => {
            #[cfg(windows)]
            let response = win::confirm(win.as_ref(), &value)?;
            #[cfg(not(windows))]
            let response = {
                let labels = value["buttons"].as_array().cloned().unwrap_or_default();
                if labels.len() != 2 {
                    bail!("Unsupported dialog");
                }
                let cancel = value["cancelId"].as_u64().unwrap_or(0).min(1) as usize;
                let accept = 1 - cancel;
                let result = rfd::MessageDialog::new()
                    .set_title(text(&value, "title"))
                    .set_description(format!(
                        "{}\n\n{}",
                        text(&value, "message"),
                        text(&value, "detail")
                    ))
                    .set_buttons(rfd::MessageButtons::OkCancelCustom(
                        labels[accept].as_str().unwrap_or("OK").to_owned(),
                        labels[cancel].as_str().unwrap_or("Cancel").to_owned(),
                    ))
                    .show();
                if let rfd::MessageDialogResult::Custom(s) = result {
                    if s == labels[accept] { accept } else { cancel }
                } else {
                    cancel
                }
            };
            Ok(json!({"response":response}))
        }
        #[cfg(windows)]
        "menu" => win::menu(&win.context("No desktop window")?, value),
        "clipboard" => {
            let text = value.as_str().context("Invalid text")?;
            if text.len() > 16 * 1024 * 1024 {
                bail!("Clipboard text too long");
            }
            arboard::Clipboard::new()?.set_text(text)?;
            Ok(Value::Bool(true))
        }
        "external" => {
            let target = value.as_str().context("Invalid link")?;
            if !external_allowed(target) {
                bail!("Unsupported link");
            }
            open::that_detached(target)?;
            Ok(Value::Null)
        }
        "open" => {
            let path = Path::new(value.as_str().context("Invalid target")?);
            let exe = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
            if !path.is_absolute() || !(path.is_dir() || (exe && path.is_file())) {
                bail!("Invalid desktop target");
            }
            open::that_detached(path)?;
            Ok(Value::Null)
        }
        _ => bail!("Unsupported platform operation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unexpected_protocols_and_unvalidated_steam_actions() {
        assert!(external_allowed("https://github.com/LuneInk/NeuralFrame"));
        assert!(external_allowed("steam://rungameid/12345"));
        for url in [
            "file:///C:/private.txt",
            "steam://run/123",
            "steam://rungameid/1/foo",
            "javascript:x",
            "ms-settings:other",
        ] {
            assert!(!external_allowed(url));
        }
    }
}
