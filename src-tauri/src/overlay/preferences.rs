use anyhow::{Result, bail, ensure};
use neuralframe_engine::storage;
use serde_json::{Value, json};
use std::{fs, io, path::Path};

pub const DAMAGED: &str = "Overlay preferences are damaged.";
const INVALID: &str = "Invalid overlay settings. F7, Home and Escape are reserved; Windows-key shortcuts are not supported.";
const CUSTOM: &str = "Invalid custom overlay theme. Pick a colour and give it a name.";

pub fn defaults() -> Value {
    json!({"enabled":true,"theme":"blue","hotkey":{"key":119,"mods":0},"custom":null})
}

// JSON 119, 119.0 and 1.19e2 are the same integer in the original UI.
// Normalize on save so the C++ hotkey reader always sees decimal digits.
fn byte(value: &Value) -> Option<u8> {
    let number = value.as_f64()?;
    (number.fract() == 0. && (0.0..=255.).contains(&number)).then_some(number as u8)
}

fn validate(v: &Value) -> Result<Value> {
    let key = byte(&v["hotkey"]["key"]).unwrap_or_default();
    let mods = byte(&v["hotkey"]["mods"]).unwrap_or(8);
    let theme = match v["theme"].as_str() {
        Some("green") => "blue",
        Some(t @ ("blue" | "teal" | "purple" | "custom")) => t,
        _ => bail!(INVALID),
    };
    ensure!(
        v["enabled"].is_boolean()
            && mods <= 7
            && key != 118
            && matches!(key,48..=90|112..=135|32..=35|37..=40|45|46),
        INVALID
    );
    let c = &v["custom"];
    let custom = if c.is_null() {
        ensure!(
            theme != "custom",
            "Create a custom theme before selecting it."
        );
        Value::Null
    } else {
        let accent = c["accent"].as_str().unwrap_or_default();
        let name = c["name"].as_str().unwrap_or_default();
        ensure!(
            accent.len() == 7
                && accent.starts_with('#')
                && accent[1..].bytes().all(|b| b.is_ascii_hexdigit())
                && !name.trim().is_empty()
                && name.encode_utf16().count() <= 32,
            CUSTOM
        );
        json!({"accent":accent.to_ascii_lowercase(),"name":name.trim()})
    };
    Ok(
        json!({"enabled":v["enabled"],"theme":theme,"hotkey":{"key":key,"mods":mods},"custom":custom}),
    )
}

pub fn read(file: &Path, migrate: bool) -> Result<Value> {
    let data = match fs::read(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(defaults()),
        other => other?,
    };
    let mut raw: Value =
        serde_json::from_slice(data.strip_prefix(&[239, 187, 191]).unwrap_or(&data))
            .map_err(|_| anyhow::anyhow!(DAMAGED))?;
    let reserved = byte(&raw["hotkey"]["key"]) == Some(118);
    if reserved {
        raw["hotkey"] = defaults()["hotkey"].take();
    }
    let value = validate(&raw).map_err(|_| anyhow::anyhow!(DAMAGED))?;
    if reserved && migrate {
        storage::atomic_write(file, &serde_json::to_vec(&value)?, true)?;
    }
    Ok(value)
}

pub fn save(file: &Path, patch: &Value) -> Result<Value> {
    let Some(patch) = patch.as_object() else {
        bail!("Invalid overlay preference")
    };
    ensure!(
        patch
            .keys()
            .all(|key| matches!(key.as_str(), "enabled" | "theme" | "hotkey" | "custom")),
        "Invalid overlay preference"
    );
    let mut raw = match read(file, false) {
        Err(e) if e.to_string() == DAMAGED => defaults(),
        other => other?,
    };
    for (k, v) in patch {
        raw[k] = v.clone();
    }
    let value = validate(&raw)?;
    storage::atomic_write(file, &serde_json::to_vec(&value)?, true)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hotkey_migration_recovery_and_custom_color() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("overlay-preferences.json");
        let mut v = defaults();
        v["hotkey"]["key"] = json!(118);
        v["theme"] = json!("green");
        fs::write(&file, format!("\u{feff}{v}")).unwrap();
        assert_eq!(read(&file, true).unwrap(), defaults());
        assert_eq!(
            fs::read(&file).unwrap(),
            serde_json::to_vec(&defaults()).unwrap()
        );
        for bad in [
            json!({"hotkey":{"key":118,"mods":0}}),
            json!({"custom":false}),
            json!({"theme":"custom"}),
            json!({"foo":true}),
        ] {
            assert!(save(&file, &bad).is_err());
            assert_eq!(read(&file, false).unwrap(), defaults());
        }
        fs::write(&file, "[").unwrap();
        assert_eq!(read(&file, false).unwrap_err().to_string(), DAMAGED);
        let saved = save(
            &file,
            &json!({"theme":"custom","custom":{"accent":"#FfeE00","name":" 游戏 "}}),
        )
        .unwrap();
        assert_eq!(saved["custom"], json!({"accent":"#ffee00","name":"游戏"}));
    }

    #[test]
    fn settings_match_cpp_hotkey_format_and_reject_invalid_patch_without_data_loss() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("overlay-preferences.json");
        let initial = json!({"enabled":true,"theme":"teal","hotkey":{"key":118.0,"mods":5.0}});
        fs::write(&file, initial.to_string())?;
        assert_eq!(read(&file, false)?["hotkey"], defaults()["hotkey"]);
        assert_eq!(fs::read_to_string(&file)?, initial.to_string());
        assert_eq!(read(&file, true)?["hotkey"], defaults()["hotkey"]);
        for key in 0..=255 {
            let supported = matches!(key,48..=90|112..=117|119..=135|32..=35|37..=40|45|46);
            let mut prefs = defaults();
            prefs["hotkey"]["key"] = json!(key);
            assert_eq!(validate(&prefs).is_ok(), supported, "{key}");
        }
        let name = "🎨".repeat(16);
        let saved = save(
            &file,
            &json!({"custom":{"accent":"#BBAaFF","name":name},"theme":"custom","hotkey":{"key":120.0,"mods":7.0}}),
        )?;
        let bytes = fs::read_to_string(&file)?;
        assert!(bytes.len() <= 1024);
        assert!(bytes.contains(r#""key":120,"mods":7"#));
        for patch in [
            json!({"hotkey":{"key":120.5,"mods":0}}),
            json!({"hotkey":{"key":120,"mods":8}}),
            json!({"hotkey":{"key":120,"mods":-1}}),
            json!({"custom":{"accent":"#123456","name":format!("{name}x")}}),
            json!({"custom":null}),
            json!({"theme":"not-a-theme"}),
            json!([]),
            Value::Null,
        ] {
            assert!(save(&file, &patch).is_err());
            assert_eq!(read(&file, false)?, saved);
        }
        Ok(())
    }
}
