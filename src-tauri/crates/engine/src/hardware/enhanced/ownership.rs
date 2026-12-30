use super::{compare_versions, items, same, string};
use crate::storage::transaction::{Transaction, original_path, set_installed_hash};
use crate::{
    components::digest_id, hardware::models::UNLOCKERS, library::version::Version, runtime,
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Preserve both the full-deployment original and the immediately preceding
/// owner. Turning one feature off restores that owner's bytes and receipt.
#[derive(Clone, Copy)]
pub(crate) enum Layer {
    Sr,
    Mfg,
}

impl Layer {
    fn label(self) -> &'static str {
        match self {
            Self::Sr => "DLSS 超分",
            Self::Mfg => "补帧",
        }
    }
    fn snapshot(
        self,
        tx: &Transaction,
        manifest: &Value,
        rel: &str,
        layered: bool,
    ) -> Result<PathBuf> {
        let dir = match self {
            Self::Sr => ".nr-sr-before",
            Self::Mfg => ".mfg-before",
        };
        if layered {
            Ok(original_path(tx.root(), manifest, &format!("{dir}/{rel}"))?)
        } else {
            Ok(original_path(tx.root(), manifest, rel)?)
        }
    }
    fn record<'a>(self, records: &'a Value, rel: &str) -> Result<Option<&'a Value>> {
        let record = records.get(rel).filter(|v| !v.is_null());
        if let Some(record) = record {
            validate_record(self.label(), rel, record)?;
        }
        Ok(record)
    }
    fn layered(record: &Value) -> bool {
        record["priorAdded"] == true || record["priorReplacement"].is_object()
    }
    pub fn can_lower(
        self,
        tx: &Transaction,
        manifest: &Value,
        records: &Value,
        rel: &str,
        next: &str,
    ) -> Result<bool> {
        let Some(record) = self.record(records, rel)? else {
            return Ok(false);
        };
        if next.is_empty()
            || record["installed"] == record["original"]
            || hash(tx, &tx.safe(rel)?)? != record["installed"]
        {
            return Ok(false);
        }
        if record["original"].is_null() {
            return Ok(true);
        }
        let backup = self.snapshot(tx, manifest, rel, Self::layered(record))?;
        Ok(
            version(tx, &backup).is_some_and(|v| compare_versions(&v, next).is_le())
                && hash(tx, &backup)? == record["original"],
        )
    }
    pub fn install(
        self,
        tx: &mut Transaction,
        manifest: &mut Value,
        records: &mut Value,
        source: &Path,
        target: &Path,
        meta: &Value,
    ) -> Result<()> {
        let label = self.label();
        let rel = tx.relative(target)?;
        let target = tx.safe(&rel)?;
        let next = hash(tx, &tx.resolve_source(source, &target)?)?;
        let current = hash(tx, &target)?;
        let prior = self.record(records, &rel)?;
        ensure!(
            prior.is_none_or(|v| v["installed"] == current),
            "{label}文件已被其他工具更改，请先核对：{rel}"
        );
        if !next.is_null() && current == next {
            return Ok(());
        }
        let mut record = prior.cloned().unwrap_or_else(|| {
            let mut value = json!({"original":current,"priorAdded":added(manifest,&rel)});
            if let Some(replacement) = replaced(manifest, &rel) {
                value["priorReplacement"] = replacement.clone();
            }
            value
        });
        let backup = self.snapshot(tx, manifest, &rel, Self::layered(&record))?;
        if prior.is_none() && !current.is_null() {
            if Self::layered(&record) {
                tx.copy(&target, &backup)?;
            } else {
                ensure!(
                    !tx.exists(&backup) || hash(tx, &backup)? == current,
                    "{label}原件与备份不一致：{rel}"
                );
            }
        }
        let mut meta = meta.clone();
        if meta.get("expectedBefore").is_none() {
            meta["expectedBefore"] = current.clone();
        }
        tx.copy_tracked(manifest, source, &target, &meta)?;
        let valid = prior.is_some()
            || if current.is_null() {
                added(manifest, &rel)
            } else {
                hash(tx, &backup)? == current
            };
        ensure!(
            valid && hash(tx, &target)? == next,
            "{label}文件已被其他工具更改，请先核对：{rel}"
        );
        record["installed"] = next;
        records[rel] = record;
        Ok(())
    }
    pub fn release(
        self,
        tx: &mut Transaction,
        manifest: &mut Value,
        records: &mut Value,
        rel: &str,
    ) -> Result<()> {
        let Some(record) = self.record(records, rel)? else {
            return Ok(());
        };
        let label = self.label();
        let target = tx.safe(rel)?;
        let current = hash(tx, &target)?;
        let installed = manifest["installedFileHashes"]
            .as_object()
            .into_iter()
            .flatten()
            .find(|(key, _)| same(key, rel))
            .map(|(_, v)| v);
        let original = &record["original"];
        ensure!(
            &current == original
                || (current == record["installed"] && installed.is_none_or(|v| v == &current)),
            "{label}文件已被其他工具更改，请先核对：{rel}"
        );
        let layered = Self::layered(record);
        if !layered {
            ensure!(
                replaced(manifest, rel)
                    .and_then(|r| r.get("originalSha256"))
                    .is_none_or(|v| v == original),
                "{label}原件备份与首次备份记录不一致：{rel}"
            );
        }
        let backup = self.snapshot(tx, manifest, rel, layered)?;
        if !original.is_null() {
            ensure!(
                hash(tx, &backup)? == *original,
                "{label}原件备份缺失或已变化：{rel}"
            );
        }
        if &current != original {
            if let Some(digest) = original.as_str() {
                tx.guarded_copy(&backup, &target, &current, digest)?;
            } else {
                tx.guarded_remove(&target, &current)?;
            }
        }
        let additions = manifest["added"]
            .as_array_mut()
            .ok_or_else(|| anyhow::anyhow!("errBackupInvalid"))?;
        additions.retain(|v| !same(string(v), rel));
        if record["priorAdded"] == true {
            additions.push(rel.into());
        }
        let replacements = manifest["replaced"]
            .as_array_mut()
            .ok_or_else(|| anyhow::anyhow!("errBackupInvalid"))?;
        replacements.retain(|v| !same(string(&v["rel"]), rel));
        if record["priorReplacement"].is_object() {
            let mut entry = record["priorReplacement"].clone();
            entry["rel"] = rel.into();
            replacements.push(entry);
        }
        set_installed_hash(manifest, rel, original.as_str().filter(|_| layered));
        if !original.is_null() {
            tx.guarded_remove(&backup, original)?;
        }
        if let Some(map) = records.as_object_mut() {
            map.remove(rel);
        }
        Ok(())
    }
}

pub(super) fn sr_files(tx: &Transaction, manifest: &Value) -> Result<Value> {
    if manifest["neuralSrFiles"].is_object() {
        return Ok(manifest["neuralSrFiles"].clone());
    }
    let nr = &manifest["neuralRendering"];
    let mut found = json!({});
    if !nr.is_object() || nr["mode"] == "off" || manifest["route"] == "optiscaler" {
        return Ok(found);
    }
    let known = hashes(&["sr-baseline", "sr-modern"], "nvngx_dlss.dll");
    for rel in files(manifest) {
        if !file_name(rel).eq_ignore_ascii_case("nvngx_dlss.dll")
            || component_write(manifest, rel).is_some()
        {
            continue;
        }
        let target = tx.safe(rel)?;
        let installed = hash(tx, &target)?;
        if installed.is_null() {
            continue;
        }
        let original = if let Some(entry) = replaced(manifest, rel) {
            let Some(version) = version(tx, &target) else {
                continue;
            };
            let expected = if !string(&entry["newVersion"]).is_empty() {
                entry["newVersion"] == version
            } else {
                items(&crate::hardware::models::CATALOG["runtimeStacks"])
                    .iter()
                    .any(|s| {
                        (string(&nr["runtimeStack"]).is_empty() || s["id"] == nr["runtimeStack"])
                            && s["dlssVersion"] == version
                    })
            };
            if entry["kind"] != "runtime" || !expected {
                continue;
            }
            let original = hash(tx, &original_path(tx.root(), manifest, rel)?)?;
            ensure!(!original.is_null(), "DLSS 超分原件备份缺失：{rel}");
            original
        } else {
            if !known.contains(&&installed) {
                continue;
            }
            Value::Null
        };
        found[rel] = json!({"installed":installed,"original":original});
    }
    Ok(found)
}

pub(super) fn adopt_component(
    tx: &mut Transaction,
    manifest: &Value,
    records: &mut Value,
    rel: &str,
) -> Result<()> {
    let Some(record) = records.get(rel) else {
        return Ok(());
    };
    let Some(digest) = component_write(manifest, rel) else {
        return Ok(());
    };
    if digest == &record["installed"] || hash(tx, &tx.safe(rel)?)? != *digest {
        return Ok(());
    }
    if Layer::layered(record) {
        let backup = Layer::Sr.snapshot(tx, manifest, rel, true)?;
        if tx.exists(&backup) {
            tx.remove(&backup)?;
        }
    }
    if let Some(map) = records.as_object_mut() {
        map.remove(rel);
    }
    Ok(())
}

pub(super) fn model_records(tx: &Transaction, manifest: &Value, dest: &Path) -> Result<Value> {
    let nr = &manifest["neuralRendering"];
    if nr["modelFiles"].is_object() {
        return Ok(nr["modelFiles"].clone());
    }
    let mut records = json!({});
    if string(&nr["sha256"]).is_empty() || nr["mode"] == "off" {
        return Ok(records);
    }
    for rel in files(manifest) {
        if !file_name(rel).eq_ignore_ascii_case("nvngx_dlssnr.dll")
            || (manifest["route"] == "optiscaler"
                && !same(&tx.safe(rel)?.to_string_lossy(), &dest.to_string_lossy()))
        {
            continue;
        }
        records[rel.replace('/', "\\").to_lowercase()] = nr["sha256"].clone();
    }
    Ok(records)
}

pub(super) fn component_revision<'a>(
    manifest: &'a Value,
    rel: &str,
) -> Option<(&'a Value, &'a Value)> {
    items(&manifest["componentHistory"])
        .iter()
        .rev()
        .find_map(|revision| {
            items(&revision["files"])
                .iter()
                .find(|entry| same(string(&entry["rel"]), rel))
                .map(|entry| (&entry["after"], &revision["at"]))
        })
}

fn component_write<'a>(manifest: &'a Value, rel: &str) -> Option<&'a Value> {
    component_revision(manifest, rel).map(|(hash, _)| hash)
}

pub(super) fn hash(tx: &Transaction, path: &Path) -> Result<Value> {
    Ok(if tx.exists(path) {
        tx.digest(path)?.into()
    } else {
        Value::Null
    })
}

pub(super) fn version(tx: &Transaction, path: &Path) -> Option<String> {
    tx.effective(path).and_then(|p| Version::open(&p).number())
}

pub(super) fn file_name(rel: &str) -> &str {
    rel.rsplit(['\\', '/']).next().unwrap_or_default()
}
pub(super) fn added(manifest: &Value, rel: &str) -> bool {
    items(&manifest["added"])
        .iter()
        .any(|v| same(string(v), rel))
}
pub(super) fn replaced<'a>(manifest: &'a Value, rel: &str) -> Option<&'a Value> {
    items(&manifest["replaced"])
        .iter()
        .find(|row| same(string(&row["rel"]), rel))
}
pub(super) fn files(manifest: &Value) -> impl Iterator<Item = &str> {
    items(&manifest["added"])
        .iter()
        .chain(items(&manifest["replaced"]).iter().map(|row| &row["rel"]))
        .filter_map(Value::as_str)
}
fn date(value: &Value) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(string(value))
        .ok()
        .map(|d| d.timestamp_millis())
}
fn hashes(ids: &[&str], name: &str) -> Vec<&'static Value> {
    items(&runtime::catalog()["packs"])
        .iter()
        .filter(|pack| ids.contains(&string(&pack["id"])))
        .flat_map(|pack| items(&pack["files"]))
        .filter(|f| file_name(string(&f["path"])).eq_ignore_ascii_case(name))
        .map(|f| &f["sha256"])
        .collect()
}

fn legacy_file(
    tx: &Transaction,
    manifest: &Value,
    found: &mut Value,
    rel: &str,
    digests: &[&Value],
    kind: &str,
) -> Result<()> {
    let replacement = replaced(manifest, rel);
    let added = added(manifest, rel);
    if (added && replacement.is_some()) || (!added && replacement.is_none_or(|r| r["kind"] != kind))
    {
        return Ok(());
    }
    let target = tx.safe(rel)?;
    let installed = hash(tx, &target)?;
    if installed.is_null() {
        return Ok(());
    }
    let original = if let Some(row) = replacement {
        let backup = original_path(tx.root(), manifest, rel)?;
        let original = hash(tx, &backup)?;
        ensure!(
            !original.is_null()
                && (string(&row["oldVersion"]).is_empty()
                    || version(tx, &backup).as_deref() == row["oldVersion"].as_str()),
            "补帧原件备份缺失或已变化：{rel}"
        );
        original
    } else {
        Value::Null
    };
    let revision = component_revision(manifest, rel);
    let recent = revision
        .and_then(|(_, at)| date(at))
        .zip(date(&manifest["mfg"]["updatedAt"]))
        .is_some_and(|(a, b)| a >= b);
    let expected = revision.is_some_and(|(hash, _)| hash == &installed)
        || (!recent && digests.contains(&&installed));
    let mismatch = kind == "runtime"
        && replacement.is_some_and(|row| {
            !string(&row["newVersion"]).is_empty()
                && !compare_versions(
                    &version(tx, &target).unwrap_or_default(),
                    string(&row["newVersion"]),
                )
                .is_eq()
        });
    ensure!(
        installed == original || (expected && !mismatch),
        "补帧文件已被其他工具更改，请先核对：{rel}"
    );
    found[rel] = json!({"original":original,"installed":installed});
    Ok(())
}

pub(super) fn mfg_files(tx: &Transaction, manifest: &Value) -> Result<Value> {
    if manifest["mfg"]["files"].is_object() {
        return Ok(manifest["mfg"]["files"].clone());
    }
    let mut found = json!({});
    let (build, name, kind) = match string(&manifest["mfg"]["backend"]) {
        "renodx-mfgunlock" => (
            &UNLOCKERS["renodxAddon"],
            "renodx-mfgunlock.addon64",
            "addon",
        ),
        "mfg-unlocker-asi" => (
            &UNLOCKERS["asiPlugin"],
            r"OptiScaler\plugins\MFGUnlocker.asi",
            "optiscaler-plugin",
        ),
        _ => return Ok(found),
    };
    let exe = tx.safe(string(&manifest["game"]["exe"]))?;
    let rel = tx.relative(&exe.with_file_name(name))?;
    legacy_file(
        tx,
        manifest,
        &mut found,
        &rel,
        &[&build["sha256"], &build["previousSha256"]],
        kind,
    )?;
    if !string(&manifest["route"]).is_empty()
        || manifest["neuralRendering"].is_object()
        || !manifest["componentOnlySince"].is_null()
    {
        return Ok(found);
    }
    let known = hashes(&["fg-baseline", "fg-modern"], "nvngx_dlssg.dll");
    for rel in files(manifest).filter(|s| file_name(s).eq_ignore_ascii_case("nvngx_dlssg.dll")) {
        if component_revision(manifest, rel).is_none()
            && items(&manifest["componentHistory"]).iter().any(|row| {
                !date(&row["at"])
                    .zip(date(&manifest["mfg"]["updatedAt"]))
                    .is_some_and(|(a, b)| a > b)
            })
        {
            continue;
        }
        legacy_file(tx, manifest, &mut found, rel, &known, "runtime")?;
    }
    Ok(found)
}

fn validate_record(label: &str, rel: &str, record: &Value) -> Result<()> {
    ensure!(
        digest_id(string(&record["installed"]))
            && record
                .get("original")
                .is_some_and(|v| v.is_null() || digest_id(string(v))),
        "{label}文件已被其他工具更改，请先核对：{rel}"
    );
    Ok(())
}

fn check_record(
    tx: &Transaction,
    manifest: &Value,
    rel: &str,
    record: &Value,
    sr: bool,
) -> Result<()> {
    let target = tx.safe(rel)?;
    let current = hash(tx, &target)?;
    if sr {
        ensure!(
            file_name(rel).eq_ignore_ascii_case("nvngx_dlss.dll"),
            "无效的 DLSS 超分备份记录：{rel}"
        );
        if component_write(manifest, rel)
            .is_some_and(|hash| hash != &record["installed"] && hash == &current)
        {
            return Ok(());
        }
    }
    let label = if sr { "DLSS 超分" } else { "补帧" };
    validate_record(label, rel, record)?;
    if !current.is_null() && current != record["installed"] && current != record["original"] {
        ensure!(
            record["priorReplacement"].is_object()
                && hash(tx, &original_path(tx.root(), manifest, rel)?)? == current,
            "{label}文件已被其他工具更改，请先核对：{rel}"
        );
    }
    if !record["original"].is_null()
        && record["priorAdded"] != true
        && !record["priorReplacement"].is_object()
    {
        ensure!(
            hash(tx, &original_path(tx.root(), manifest, rel)?)? == record["original"],
            "{label}原件备份缺失或已变化：{rel}"
        );
    }
    Ok(())
}

pub fn assert_owned_files(tx: &Transaction, manifest: &Value) -> Result<()> {
    for (rel, record) in manifest["neuralSrFiles"].as_object().into_iter().flatten() {
        check_record(tx, manifest, rel, record, true)?;
    }
    for (rel, record) in mfg_files(tx, manifest)?.as_object().into_iter().flatten() {
        check_record(tx, manifest, rel, record, false)?;
    }
    super::shared::check_owned(tx, manifest)
}

/// An independent component update takes ownership of its own published
/// digest. An unknown replacement must stop both feature removal and restore.
pub fn check_model(
    tx: &Transaction,
    manifest: &Value,
    rel: &str,
    replacement: Option<&Value>,
) -> Result<()> {
    let nr = &manifest["neuralRendering"];
    if !rel
        .rsplit(['\\', '/'])
        .next()
        .is_some_and(|n| n.eq_ignore_ascii_case("nvngx_dlssnr.dll"))
        || !nr.is_object()
        || nr["mode"] == "off"
    {
        return Ok(());
    }
    let expected = if nr["modelFiles"].is_object() {
        &nr["modelFiles"][rel.replace('/', "\\").to_lowercase()]
    } else {
        &nr["sha256"]
    };
    let target = tx.safe(rel)?;
    if string(expected).is_empty() || !tx.exists(&target) {
        return Ok(());
    }
    let current = tx.digest(&target)?;
    if expected == &current || component_write(manifest, rel).is_some_and(|hash| hash == &current) {
        return Ok(());
    }
    if let Some(row) = replacement {
        let original = original_path(tx.root(), manifest, string(&row["rel"]))?;
        if tx.exists(&original) && tx.digest(&original)? == current {
            return Ok(());
        }
    }
    bail!("神经渲染模型已被其他工具更改：{rel}")
}
