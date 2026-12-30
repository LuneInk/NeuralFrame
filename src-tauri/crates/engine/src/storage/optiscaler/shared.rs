//! Field-level ownership for an existing, third-party OptiScaler.ini. Never
//! replace a later player edit with a stale whole-file backup.
use super::*;
use crate::hardware::enhanced::ini;
use crate::storage::transaction::original_path;
use anyhow::Context;

const KIND: &str = "optiscaler-shared-config";
const ASI: &str = "mfg-unlocker-asi";
const COUNTS: [&str; 2] = ["InterpolationCount", "OverrideInterpolationCount"];
const DYNAMIC: [&str; 2] = ["ForceDMFG", "OverrideForceDMFG"];

pub fn encode(original: &[u8], text: &str) -> Vec<u8> {
    if original.starts_with(&[0xff, 0xfe]) {
        [0xff, 0xfe]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect()
    } else if original.starts_with(&[0xef, 0xbb, 0xbf]) {
        [0xef, 0xbb, 0xbf].into_iter().chain(text.bytes()).collect()
    } else {
        text.as_bytes().to_vec()
    }
}

fn section_present(contents: &str, name: &str) -> bool {
    let header = format!("[{name}]");
    contents
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case(&header))
}

fn original(tx: &Transaction, manifest: &Value, rel: &str) -> Result<Option<String>> {
    if !rows(&manifest["replaced"]).iter().any(|v| v["rel"] == rel) {
        return Ok(None);
    }
    let path = original_path(tx.root(), manifest, rel)?;
    if !tx.exists(&path) {
        return Ok(None);
    }
    Ok(Some(ini::decode(&tx.read(&path)?)))
}

fn legacy_asi(tx: &Transaction, manifest: &Value, rel: &str) -> Result<Option<Value>> {
    let old = &manifest["mfg"];
    if old["backend"] != ASI
        || Path::new(rel).parent() != Path::new(text(&manifest["game"]["exe"])).parent()
    {
        return Ok(None);
    }
    let base = original(tx, manifest, rel)?;
    if base.is_none() && !old["optiDlssg"].is_object() {
        return Ok(None);
    }
    let mut fields = Vec::new();
    let mut created = Vec::new();
    let mut recover = |section: &str, name: &str, value: &str, fallback: Option<&Value>| {
        if fallback.is_none() && base.is_none() {
            return;
        }
        let prior = base.as_ref().and_then(|data| ini::get(data, section, name));
        let before = match fallback {
            Some(v) if !(*v == "auto" && base.is_some() && prior.is_none()) => v.clone(),
            _ => json!(prior),
        };
        if before != value {
            fields.push(json!({"section":section,"key":name,"value":value,"before":before}));
        }
        if base
            .as_ref()
            .is_some_and(|data| !section_present(data, section))
            && !created.iter().any(|v| v == section)
        {
            created.push(section.to_string());
        }
    };
    recover("Plugins", "LoadAsiPlugins", "true", None);
    if old["optiDlssg"].is_object() {
        let count = old["multiplier"]
            .as_i64()
            .map(|v| (v - 1).to_string())
            .unwrap_or_else(|| "NaN".into());
        for name in COUNTS.into_iter().chain(DYNAMIC) {
            if let Some(value) = old["optiDlssg"].get(name) {
                recover(
                    "DLSSG",
                    name,
                    if COUNTS.contains(&name) {
                        &count
                    } else {
                        "false"
                    },
                    Some(value),
                );
            }
        }
    } else {
        recover("MfgUnlock", "Enabled", "true", None);
        recover(
            "MfgUnlock",
            "ForceMultiplier",
            &old["multiplier"].to_string(),
            None,
        );
        let config = Path::new(rel)
            .with_file_name("RTXMFG-Universal.json")
            .to_string_lossy()
            .into_owned();
        if (rows(&manifest["added"]).iter().any(|v| *v == config)
            || rows(&manifest["replaced"])
                .iter()
                .any(|v| v["rel"] == config))
            && let Ok(path) = tx.safe(&config)
            && let Ok(bytes) = tx.read(&path)
            && let Ok(data) = serde_json::from_str::<Value>(&ini::decode(&bytes))
            && let Some(value) = data["temporalFix"].as_bool()
        {
            recover("MfgUnlock", "TemporalFix", &value.to_string(), None);
        }
    }
    Ok(Some(json!({"fields":fields,"created":created})))
}

fn legacy_neural(tx: &Transaction, manifest: &Value, rel: &str) -> Result<Option<Value>> {
    if !manifest["neuralRendering"].is_object()
        || Path::new(rel).parent() != Path::new(text(&manifest["game"]["exe"])).parent()
    {
        return Ok(None);
    }
    let Some(base) = original(tx, manifest, rel)? else {
        return Ok(None);
    };
    let before = ini::get(&base, "DlssNr", "Enabled");
    let value = if manifest["neuralRendering"]["mode"] == "off" {
        "false"
    } else {
        "true"
    };
    let fields = if before == Some(value) {
        json!([])
    } else {
        json!([{"section":"DlssNr","key":"Enabled","before":before,"value":value}])
    };
    let created = if section_present(&base, "DlssNr") {
        json!([])
    } else {
        json!(["DlssNr"])
    };
    Ok(Some(json!({"fields":fields,"created":created})))
}

pub fn recover_legacy(tx: &Transaction, manifest: &mut Value) -> Result<()> {
    if manifest["mfg"]["backend"] != ASI {
        return Ok(());
    }
    let path = tx
        .safe(text(&manifest["game"]["exe"]))?
        .with_file_name("OptiScaler.ini");
    let rel = tx.relative(&path)?;
    if !manifest["mfgOptiConfigs"][&rel].is_object()
        && let Some(record) = legacy_asi(tx, manifest, &rel)?
    {
        manifest["mfgOptiConfigs"][rel] = record;
    }
    Ok(())
}

fn created(record: &Value) -> Vec<String> {
    rows(&record["created"])
        .iter()
        .map(|v| text(v).to_owned())
        .collect()
}
fn set(
    contents: &mut String,
    record: &mut Value,
    section: &str,
    name: &str,
    next: &str,
) -> Result<()> {
    let before = ini::get(contents, section, name);
    if before == Some(next) {
        return Ok(());
    }
    let fields = record["fields"]
        .as_array_mut()
        .context("errBackupInvalid")?;
    if let Some(previous) = fields
        .iter_mut()
        .find(|field| field["section"] == section && field["key"] == name)
    {
        if previous["value"] != json!(before) {
            previous["before"] = json!(before);
        }
        previous["value"] = json!(next);
    } else {
        fields.push(json!({"section":section,"key":name,"before":before,"value":next}));
    }
    let mut sections = created(record);
    *contents = ini::edit_field(contents, section, name, Some(next), &mut sections);
    record["created"] = json!(sections);
    Ok(())
}

fn revert(contents: &mut String, records: &[&Value]) {
    let mut sections: Vec<_> = records.iter().flat_map(|record| created(record)).collect();
    for field in records.iter().flat_map(|r| rows(&r["fields"])) {
        let section = text(&field["section"]);
        let key = text(&field["key"]);
        if ini::get(contents, section, key) == field["value"].as_str() {
            *contents = ini::edit_field(
                contents,
                section,
                key,
                field["before"].as_str(),
                &mut sections,
            );
        }
    }
}

fn publish(
    tx: &mut Transaction,
    manifest: &mut Value,
    file: &Path,
    original: &[u8],
    contents: &str,
) -> Result<()> {
    if contents != ini::decode(original) {
        tx.write_tracked(
            manifest,
            file,
            &encode(original, contents),
            &json!({"kind":KIND,"expectedBefore":crate::components::hash(original)}),
        )?;
    }
    Ok(())
}

pub fn configure_neural(
    tx: &mut Transaction,
    manifest: &mut Value,
    file: &Path,
    enabled: bool,
) -> Result<()> {
    if !tx.exists(file) {
        return Ok(());
    }
    let rel = tx.relative(file)?;
    let bytes = tx.read(file)?;
    let mut contents = ini::decode(&bytes);
    if !manifest["neuralOptiConfigs"][&rel].is_object() {
        let record =
            legacy_neural(tx, manifest, &rel)?.unwrap_or_else(|| json!({"fields":[],"created":[]}));
        manifest["neuralOptiConfigs"][&rel] = record;
    }
    set(
        &mut contents,
        &mut manifest["neuralOptiConfigs"][rel],
        "DlssNr",
        "Enabled",
        &enabled.to_string(),
    )?;
    publish(tx, manifest, file, &bytes, &contents)
}

pub fn configure_asi(
    tx: &mut Transaction,
    manifest: &mut Value,
    file: &Path,
    multiplier: Option<u32>,
) -> Result<()> {
    let rel = tx.relative(file)?;
    let record = if manifest["mfgOptiConfigs"][&rel].is_object() {
        Some(manifest["mfgOptiConfigs"][&rel].clone())
    } else {
        legacy_asi(tx, manifest, &rel)?
    };
    let multiplier = multiplier.filter(|v| *v > 0);
    if !tx.exists(file) || record.is_none() && multiplier.is_none() {
        return Ok(());
    }
    let bytes = tx.read(file)?;
    let mut contents = ini::decode(&bytes);
    let known = record.is_some();
    let mut active = record.unwrap_or_else(|| json!({"fields":[],"created":[]}));
    if let Some(n) = multiplier {
        set(
            &mut contents,
            &mut active,
            "Plugins",
            "LoadAsiPlugins",
            "true",
        )?;
        set(&mut contents, &mut active, "FrameGen", "Enabled", "true")?;
        set(
            &mut contents,
            &mut active,
            "FrameGen",
            "FGNvngxReplacement",
            "none",
        )?;
        for key in COUNTS {
            set(
                &mut contents,
                &mut active,
                "DLSSG",
                key,
                &(n - 1).to_string(),
            )?;
        }
        for key in DYNAMIC {
            if ini::get(&contents, "DLSSG", key)
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            {
                set(&mut contents, &mut active, "DLSSG", key, "false")?;
            }
        }
    } else {
        revert(&mut contents, &[&active]);
        active["fields"] = json!([]);
    }
    manifest["mfgOptiConfigs"][&rel] = active;
    if known
        && manifest["route"].is_null()
        && let Some(row) = manifest["replaced"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .find(|row| row["rel"] == rel && row["kind"] == "config")
    {
        row["kind"] = json!(KIND);
    }
    publish(tx, manifest, file, &bytes, &contents)
}

pub fn external(tx: &Transaction, manifest: &Value, item: &Value) -> Result<bool> {
    let rel = text(&item["rel"]);
    if !Path::new(rel)
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("OptiScaler.ini"))
        || manifest["optiscaler"].is_object()
        || manifest["route"] == "anr"
    {
        return Ok(false);
    }
    Ok(manifest["mfgOptiConfigs"][rel].is_object()
        || manifest["neuralOptiConfigs"][rel].is_object()
        || item["kind"] == KIND
        || legacy_asi(tx, manifest, rel)?.is_some()
        || legacy_neural(tx, manifest, rel)?.is_some())
}

pub fn restore_external(tx: &mut Transaction, manifest: &Value, item: &Value) -> Result<bool> {
    if !external(tx, manifest, item)? {
        return Ok(false);
    }
    let rel = text(&item["rel"]);
    let file = tx.safe(rel)?;
    if !tx.exists(&file) {
        return Ok(true);
    }
    let asi = &manifest["mfgOptiConfigs"][rel];
    let neural = &manifest["neuralOptiConfigs"][rel];
    let legacy_asi = if asi.is_null() {
        legacy_asi(tx, manifest, rel)?
    } else {
        None
    };
    let legacy_neural = if neural.is_null() {
        legacy_neural(tx, manifest, rel)?
    } else {
        None
    };
    let shared = manifest["performanceMonitor"]["shared"]
        .get(rel)
        .unwrap_or(&manifest["graphicsRoute"]["shared"][rel]);
    let records: Vec<_> = [
        legacy_asi.as_ref().unwrap_or(asi),
        legacy_neural.as_ref().unwrap_or(neural),
        shared,
    ]
    .into_iter()
    .filter(|v| v.is_object())
    .collect();
    if !records.is_empty() {
        let bytes = tx.read(&file)?;
        let mut contents = ini::decode(&bytes);
        revert(&mut contents, &records);
        if contents != ini::decode(&bytes) {
            tx.write(&file, &encode(&bytes, &contents))?;
        }
    }
    Ok(true)
}
