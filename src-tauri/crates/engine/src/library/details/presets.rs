//! Read only the numeric and toggle fields available on the installed build.
//! Custom INI keys, file paths and the model enable switch are never imported.
use super::{Path, Value, hosts::Config, json, text};
use crate::storage::{
    checked_child,
    optiscaler::{CONTROLS, build, normalize_value},
    replace::file_info,
};
use std::{
    fs::{self, File},
    io::{self, Read},
};

fn fields(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

fn parameters(path: &Path, options: &Value, keys: &Value) -> Option<Value> {
    let mut file = File::open(path).ok()?;
    let stat = file.metadata().ok()?;
    if !stat.is_file()
        || !(1..=64 * 1024).contains(&stat.len())
        || file_info(&file).ok()?.nNumberOfLinks != 1
    {
        return None;
    }
    let mut bytes = vec![0u8; stat.len() as usize];
    file.read_exact(&mut bytes).ok()?;
    let config = Config::parse(
        std::str::from_utf8(&bytes)
            .ok()?
            .trim_start_matches('\u{feff}'),
    )?;
    if !config.unambiguous(keys) || config.get("DlssNr", "PresetVersion") != Some("1") {
        return None;
    }
    let mut values = json!({});
    for (key, choices) in fields(options) {
        if let Some(raw) = config.get("DlssNr", key) {
            let value = normalize_value(raw, choices);
            if value != "custom" {
                values[key] = json!(value)
            }
        }
    }
    Some(values)
}

fn read(root: &Path, install: &Value, capabilities: &Value, result: &mut Value) -> io::Result<()> {
    let exe = checked_child(root, text(&install["exe"]))?;
    let dir = exe.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let config = checked_child(dir, "OptiScaler.ini")?;
    fs::metadata(&config)?;
    if let Some(config) = Config::load(&config)
        && config.unambiguous(&json!({"dlssnr":["enabled"]}))
    {
        result["enabled"] = json!(
            config
                .get("DlssNr", "Enabled")
                .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        );
    }
    let folder = checked_child(dir, "nr-presets")?;
    let entries = match fs::read_dir(&folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    result["folder"] = json!(folder);
    let mut options = CONTROLS["fields"].clone();
    if capabilities["passes"] == true {
        for pass in [2, 3] {
            for (key, choices) in fields(&CONTROLS["passOptions"]) {
                options[format!("Pass{pass}{key}")] = choices.clone();
            }
        }
    }
    let keys = json!({"dlssnr":std::iter::once("presetversion".to_owned())
        .chain(fields(&options).map(|(k,_)|k.to_ascii_lowercase())).collect::<Vec<_>>()});
    let mut candidates = 0;
    let mut items = Vec::new();
    for (index, entry) in entries.enumerate() {
        if index == 512 {
            result["truncated"] = json!(true);
            break;
        }
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !entry.file_type()?.is_file()
            || name.len() <= 4
            || !name.to_ascii_lowercase().ends_with(".ini")
            || name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])
            || name.bytes().any(|c| c < 32)
        {
            continue;
        }
        let Ok(path) = checked_child(&folder, &name) else {
            continue;
        };
        candidates += 1;
        if candidates > 64 {
            result["truncated"] = json!(true);
            break;
        }
        if let Some(values) = parameters(&path, &options, &keys) {
            items.push(json!({"name":&name[..name.len()-4],"values":values}));
        }
    }
    items.sort_by(|a, b| crate::library::compare_names(text(&a["name"]), text(&b["name"]), true));
    result["items"] = Value::Array(items);
    Ok(())
}

pub fn inspect(root: &Path, install: &Value) -> Option<Value> {
    let host = &install["optiscaler"];
    if install["route"] != "optiscaler" || host["installed"] != true {
        return None;
    }
    let caps = &build(text(&host["version"]))?["capabilities"];
    if caps["presets"] != true {
        return None;
    }
    let mut result = json!({"items":[],"enabled":false});
    if read(root, install, caps, &mut result).is_err() {
        result["unavailable"] = json!(true)
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_supported_fields_from_unambiguous_private_presets() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let dir = root.join("nr-presets");
        fs::create_dir(&dir).unwrap();
        let version = CONTROLS["builds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["capabilities"]["presets"] == true)
            .unwrap();
        let install = json!({"exe":"Game.exe","route":"optiscaler","optiscaler":{"installed":true,"version":version["id"]}});
        fs::write(root.join("OptiScaler.ini"), "[DlssNr]\nEnabled=True").unwrap();
        let valid = "[DlssNr]\nPresetVersion=1\nEnabled=false\nRunBeforeSR=1\nWorkingScale=0.50\nPasses=4\nPath=C:\\test";
        fs::write(dir.join("Choice 10.ini"), valid).unwrap();
        fs::write(dir.join("Choice 2.ini"), valid).unwrap();
        fs::write(dir.join("duplicate.ini"), format!("{valid}\nPASSES=2")).unwrap();
        fs::write(dir.join("ignored.ini"), valid).unwrap();
        fs::hard_link(dir.join("ignored.ini"), dir.join("alias.ini")).unwrap();
        let response = inspect(root, &install).unwrap();
        assert_eq!(response["enabled"], true);
        let items = response["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0],
            json!({"name":"Choice 2","values":{"RunBeforeSR":"true","WorkingScale":"0.5"}})
        );
        assert_eq!(items[1]["name"], "Choice 10");
    }
}
