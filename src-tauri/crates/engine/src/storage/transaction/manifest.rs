//! Permanent, first-install originals are distinct from the short-lived
//! transaction snapshots. Never reconstruct a missing original on reinstall.
use super::*;
use crate::{library::version::Version, pe::Pe};
use chrono::{SecondsFormat, Utc};

pub fn original_path(root: &Path, manifest: &Value, rel: &str) -> Result<PathBuf> {
    let prefix = match manifest.get("backupPrefix") {
        None | Some(Value::Null) => "",
        Some(v) => v.as_str().ok_or(Invalid)?,
    };
    if !prefix.is_empty()
        && !prefix
            .strip_prefix("originals/")
            .is_some_and(journal::valid_id)
    {
        return Err(Invalid);
    }
    let rel = journal::normalize(rel)?;
    child(root, &format!("{BACKUP}/{prefix}/{rel}"))
}

fn rel_key(rel: &str) -> String {
    journal::normalize(rel).unwrap_or_default().to_lowercase()
}

fn file_name(rel: &str) -> &str {
    rel.rsplit(['/', '\\']).next().unwrap_or("")
}

fn same_rel(value: &Value, rel: &str) -> bool {
    value
        .as_str()
        .is_some_and(|name| rel_key(name) == rel_key(rel))
}

fn as_array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn contains(list: &Value, rel: &str) -> bool {
    as_array(list).iter().any(|name| same_rel(name, rel))
}

fn previous<'a>(manifest: &'a Value, rel: &str) -> Option<&'a Value> {
    as_array(&manifest["replaced"])
        .iter()
        .find(|row| same_rel(&row["rel"], rel))
}

pub fn migrate_off(manifest: &mut Value) {
    let nr = &manifest["neuralRendering"];
    if nr["mode"] != "off"
        || nr["filesReleased"] == true
        || !(manifest["route"].is_null()
            || matches!(
                manifest["route"].as_str(),
                Some("native" | "renodx" | "feeder" | "optiscaler")
            ))
    {
        return;
    }
    let history = as_array(&manifest["componentHistory"]);
    let keep = |value: &Value| {
        let Some(rel) = value.as_str() else {
            return true;
        };
        if !file_name(rel).eq_ignore_ascii_case("nvngx_dlssnr.dll") {
            return true;
        }
        history
            .iter()
            .rev()
            .find(|revision| {
                as_array(&revision["files"])
                    .iter()
                    .any(|file| same_rel(&file["rel"], rel))
            })
            .is_some_and(|revision| {
                nr["updatedAt"]
                    .as_str()
                    .is_none_or(|at| revision["at"].as_str().is_some_and(|t| t >= at))
            })
    };
    let added: Vec<_> = as_array(&manifest["added"])
        .iter()
        .filter(|rel| keep(rel))
        .cloned()
        .collect();
    let replaced: Vec<_> = as_array(&manifest["replaced"])
        .iter()
        .filter(|row| (row.get("kind").is_some() && row["kind"] != "runtime") || keep(&row["rel"]))
        .cloned()
        .collect();
    manifest["added"] = Value::Array(added);
    manifest["replaced"] = Value::Array(replaced);
}

pub fn set_installed_hash(manifest: &mut Value, rel: &str, hash: Option<&str>) {
    let k = rel_key(rel);
    if let Some(hash) = hash {
        if !manifest["installedFileHashes"].is_object() {
            manifest["installedFileHashes"] = json!({});
        }
        manifest["installedFileHashes"][k] = json!(hash);
    } else if let Some(hashes) = manifest
        .get_mut("installedFileHashes")
        .and_then(Value::as_object_mut)
    {
        hashes.shift_remove(&k);
    }
}

fn require_user_file(rel: &str) -> Result<()> {
    if rel
        .split(['/', '\\'])
        .next()
        .is_some_and(|part| part.eq_ignore_ascii_case(BACKUP))
    {
        return Err(Unsafe);
    }
    Ok(())
}

fn remember_replacement(
    manifest: &mut Value,
    rel: &str,
    hash: &str,
    old: Value,
    meta: &Value,
) -> Result<()> {
    let records = manifest["replaced"].as_array_mut().ok_or(Invalid)?;
    if let Some(record) = records.iter_mut().find(|row| same_rel(&row["rel"], rel)) {
        if let Some(version) = meta.get("newVersion") {
            record["newVersion"] = version.clone();
        } else {
            record
                .as_object_mut()
                .ok_or(Invalid)?
                .shift_remove("newVersion");
        }
        if meta["kind"].is_string()
            && (record["kind"].is_null() || record["kind"] == "optiscaler-shared-config")
        {
            record["kind"] = meta["kind"].clone();
        }
    } else {
        let mut record = json!({"rel":rel,"originalSha256":hash,"oldVersion":old});
        for field in ["newVersion", "kind"] {
            if let Some(value) = meta.get(field) {
                record[field] = value.clone();
            }
        }
        records.push(record);
    }
    Ok(())
}

impl Transaction {
    pub(crate) fn disable_model_source(&mut self) {
        self.sources.remove("nvngx_dlssnr.dll");
    }
    pub fn set_sources(&mut self, sources: HashMap<String, (PathBuf, u32, String)>) {
        self.sources = sources;
    }

    pub fn resolve_source(&self, source: &Path, dest: &Path) -> Result<PathBuf> {
        let rel = self.relative(dest)?;
        let name = file_name(&rel).to_ascii_lowercase();
        if !rel
            .split(['/', '\\'])
            .any(|part| part.eq_ignore_ascii_case(BACKUP))
            && let Some((cache, bits, hash)) = self.sources.get(&name)
            && let Some(input) = self.effective(source)
            && Pe::open(&input)?.and_then(|pe| pe.bitness(true, false)) == Some(*bits)
        {
            if self.digest(cache)? != *hash
                || Pe::open(cache)?.and_then(|pe| pe.bitness(true, false)) != Some(*bits)
            {
                return Err(changed(&rel));
            }
            return Ok(cache.clone());
        }
        Ok(source.to_owned())
    }

    pub fn active_manifest(&self) -> Result<Option<Value>> {
        let file = self.safe(MANIFEST)?;
        if matches!(self.data(&file)?, Data::Removed) {
            return Ok(None);
        }
        let mut value = self.read_json(&file).map_err(|_| Invalid)?;
        if value["version"] != 1 {
            return Err(Invalid);
        }
        if value["added"].is_array() {
            migrate_off(&mut value);
        }
        Ok(Some(value))
    }

    pub fn begin_manifest(&self, exe: &Path, api: &str, require_same_exe: bool) -> Result<Value> {
        self.begin_manifest_from(exe, api, require_same_exe, self.active_manifest()?)
    }

    pub(in crate::storage) fn begin_manifest_from(
        &self,
        exe: &Path,
        api: &str,
        require_same_exe: bool,
        previous: Option<Value>,
    ) -> Result<Value> {
        let rel = self.relative(exe)?;
        let mut manifest = match previous {
            Some(mut value) => {
                if value["restorePhase"]
                    .as_str()
                    .is_some_and(|p| !p.is_empty())
                {
                    return Err(interrupted());
                }
                if require_same_exe
                    && let Some(previous) = value["game"]["exe"].as_str()
                    && !previous.is_empty()
                    && rel_key(previous) != rel_key(&rel)
                {
                    return Err(Rejected(
                        "errPreviewChanged",
                        "请先在安装方式中切换到所选游戏程序，再修改图形参数。".into(),
                    ));
                }
                if value["backupPrefix"].is_null() {
                    value["backupPrefix"] = json!("");
                }
                value
            }
            None => json!({"version":1,"backupPrefix":format!("originals/{}",Uuid::new_v4())}),
        };
        manifest["date"] = json!(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true));
        manifest["game"] = json!({"dir":self.root,"exe":rel,"api":api});
        for field in ["replaced", "added", "addedDirs"] {
            if !manifest[field].is_array() {
                manifest[field] = json!([]);
            }
        }
        let mut hook = json!({"installedByUs":false,"file":null,"filesAdded":[]});
        if let Some(existing) = manifest["reshade"].as_object() {
            for (name, value) in existing {
                hook[name] = value.clone();
            }
        }
        manifest["reshade"] = hook;
        Ok(manifest)
    }

    pub fn save_manifest(&mut self, manifest: &Value) -> Result<()> {
        if manifest["version"] != 1 {
            return Err(Invalid);
        }
        self.write_json(&self.safe(MANIFEST)?, manifest)
    }

    pub fn assert_file_state(&self, file: &Path, expected: &Value) -> Result<()> {
        let rel = self.relative(file)?;
        if expected.is_null() && !self.exists(file) {
            return Ok(());
        }
        if let Some(hash) = expected.as_str()
            && self.is_file(file)
            && self.digest(file)? == hash
        {
            return Ok(());
        }
        Err(changed(&rel))
    }

    pub fn save_original(&mut self, manifest: &Value, source: &Path) -> Result<String> {
        let rel = self.relative(source)?;
        require_user_file(&rel)?;
        let backup = original_path(&self.root, manifest, &rel)?;
        let prior = previous(manifest, &rel);
        if prior.is_some() && !self.exists(&backup) {
            return Err(Invalid);
        }
        let expected = match prior {
            Some(row) => row.get("originalSha256").cloned(),
            None => Some(json!(self.digest(source)?)),
        };
        if !self.exists(&backup) {
            self.start()?;
            self.capture_one(&backup, None, true)?;
            self.assert_file_state(&backup, &Value::Null)?;
            let data = self.data(source)?;
            self.apply(&backup, data, Some(source.to_owned()), true, false)?;
        }
        let hash = self.digest(&backup)?;
        if expected.is_some_and(|value| value != hash) {
            return Err(Invalid);
        }
        Ok(hash)
    }

    pub fn track_before_write(
        &mut self,
        manifest: &mut Value,
        target: &Path,
        meta: &Value,
        expected: Option<&str>,
    ) -> Result<String> {
        let rel = self.relative(target)?;
        require_user_file(&rel)?;
        let before = meta.get("expectedBefore");
        if let Some(hash) = before {
            self.assert_file_state(target, hash)?;
        }
        self.start()?;
        self.capture_one(target, expected, before.is_some())?;
        if let Some(hash) = before {
            self.assert_file_state(target, hash)?;
        }
        set_installed_hash(manifest, &rel, None);
        let mut missing = Vec::new();
        for dir in target
            .ancestors()
            .skip(1)
            .take_while(|dir| *dir != self.root)
        {
            if !self.exists(dir) {
                missing.push(self.relative(dir)?);
            }
        }
        for name in missing.iter().rev() {
            if !contains(&manifest["addedDirs"], name) {
                manifest["addedDirs"]
                    .as_array_mut()
                    .ok_or(Invalid)?
                    .push(json!(name));
            }
        }
        if !contains(&manifest["added"], &rel) {
            if self.exists(target) {
                let backup = original_path(&self.root, manifest, &rel)?;
                let hash = if file_name(&rel).eq_ignore_ascii_case("nvngx_dlssnr.dll")
                    && self.exists(&backup)
                    && previous(manifest, &rel).is_none()
                {
                    // Older NR Off receipts released ownership without removing
                    // the slot. Back up the newly claimed game version first.
                    let hash = self.digest(target)?;
                    self.copy(target, &backup)?;
                    if self.digest(&backup)? != hash {
                        return Err(Invalid);
                    }
                    hash
                } else {
                    self.save_original(manifest, target)?
                };
                let old = meta.get("oldVersion").cloned().unwrap_or_else(|| {
                    json!(
                        self.effective(target)
                            .and_then(|file| Version::open(&file).number())
                    )
                });
                remember_replacement(manifest, &rel, &hash, old, meta)?;
            } else if previous(manifest, &rel).is_some() {
                // A missing deployment is still a replacement. Reinstall it
                // only if the receipt's original remains recoverable.
                self.save_original(manifest, target)?;
            } else {
                manifest["added"]
                    .as_array_mut()
                    .ok_or(Invalid)?
                    .push(json!(rel));
            }
        }
        Ok(rel)
    }

    fn apply_tracked(
        &mut self,
        manifest: &mut Value,
        dest: &Path,
        data: Data,
        source: Option<&Path>,
        meta: &Value,
    ) -> Result<()> {
        let installed = data.hash()?;
        let rel = self.track_before_write(manifest, dest, meta, Some(&installed))?;
        set_installed_hash(manifest, &rel, Some(&installed));
        if source.is_some()
            && matches!(
                file_name(&rel).to_ascii_lowercase().as_str(),
                "renodx-dlss.addon64"
                    | "renodx-dlss5.addon64"
                    | "dlss5-feed.addon32"
                    | "dlss5-feed.addon64"
            )
        {
            if !manifest["neuralConsumers"].is_object() {
                manifest["neuralConsumers"] = json!({});
            }
            manifest["neuralConsumers"][rel_key(&rel)] = json!(installed);
        }
        self.save_manifest(manifest)?;
        if let Some(expected) = meta.get("expectedBefore") {
            self.assert_file_state(dest, expected)?;
        }
        self.apply(
            &self.safe(&rel)?,
            data,
            source.map(Path::to_owned),
            meta.get("expectedBefore").is_some_and(Value::is_null),
            false,
        )
    }

    pub fn write_tracked(
        &mut self,
        manifest: &mut Value,
        dest: &Path,
        bytes: &[u8],
        meta: &Value,
    ) -> Result<()> {
        self.apply_tracked(manifest, dest, Data::Bytes(bytes.into()), None, meta)
    }

    pub fn copy_tracked(
        &mut self,
        manifest: &mut Value,
        source: &Path,
        dest: &Path,
        meta: &Value,
    ) -> Result<()> {
        let rel = self.relative(dest)?;
        let resolved;
        let source = if meta["kind"] != "component-rollback" && meta["fixedSource"] != true {
            resolved = self.resolve_source(source, dest)?;
            resolved.as_path()
        } else {
            source
        };
        let actual = self
            .effective(source)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let existing = self.effective(dest);
        let name = file_name(&rel).to_ascii_lowercase();
        let feature = match name.as_str() {
            "nvngx_dlss.dll" => Some("sr"),
            "nvngx_dlssg.dll" => Some("fg"),
            "nvngx_dlssd.dll" => Some("rr"),
            "nvngx_dlssnr.dll" => Some("nr"),
            "sl.dlss_g.dll" => Some("sl-fg"),
            _ => None,
        };
        if meta["kind"] != "component-rollback"
            && let Some(role) = feature
            && std::iter::once(&actual)
                .chain(existing.iter())
                .any(|p| !Version::open(p).matches_nvidia(role))
        {
            return Err(Rejected(
                "errRuntimeIdentity",
                format!("DLSS 运行库的组件身份与目标文件名不符：{rel}"),
            ));
        }
        if let Some(bits) = meta["runtimeBitness"].as_u64().filter(|v| *v != 0) {
            for path in std::iter::once(&actual).chain(existing.iter()) {
                if Pe::open(path)?
                    .and_then(|pe| pe.bitness(true, false))
                    .map(u64::from)
                    != Some(bits)
                {
                    return Err(Rejected(
                        "errRuntimeArchitecture",
                        "errRuntimeArchitecture".into(),
                    ));
                }
            }
        }
        let mut meta = meta.clone();
        if meta["newVersion"].as_str().is_some_and(|v| !v.is_empty()) {
            meta["newVersion"] = json!(Version::open(&actual).number());
        }
        self.apply_tracked(manifest, dest, self.data(source)?, Some(source), &meta)
    }

    /// Release one component without changing files owned by a later writer.
    pub fn restore_tracked(&mut self, manifest: &mut Value, relative: &str) -> Result<()> {
        let file = self.safe(relative)?;
        let rel = self.relative(&file)?;
        require_user_file(&rel)?;
        let replacement = previous(manifest, &rel);
        if replacement.is_none() && !contains(&manifest["added"], &rel) {
            return Ok(());
        }
        let expected = manifest["installedFileHashes"].get(rel_key(&rel));
        let current = if self.exists(&file) {
            Some(self.digest(&file)?)
        } else {
            None
        };
        let original = if let Some(entry) = replacement {
            let source = original_path(&self.root, manifest, &rel)?;
            if !self.is_file(&source) {
                return Err(Invalid);
            }
            let hash = self.digest(&source)?;
            if entry
                .get("originalSha256")
                .is_some_and(|value| *value != hash)
            {
                return Err(Invalid);
            }
            Some((source, hash))
        } else {
            None
        };
        if let Some(hash) = &current
            && expected.is_some_and(|value| *value != *hash)
            && original.as_ref().is_none_or(|(_, value)| hash != value)
        {
            return Err(changed(&rel));
        }
        if let Some((source, hash)) = original {
            if current.as_deref() != Some(hash.as_str()) {
                self.copy(&source, &file)?;
                if self.digest(&file)? != hash {
                    return Err(changed(&rel));
                }
            }
            self.remove(&source)?;
        } else {
            self.remove(&file)?;
        }
        manifest["added"]
            .as_array_mut()
            .ok_or(Invalid)?
            .retain(|item| !same_rel(item, &rel));
        manifest["replaced"]
            .as_array_mut()
            .ok_or(Invalid)?
            .retain(|row| !same_rel(&row["rel"], &rel));
        set_installed_hash(manifest, &rel, None);
        self.save_manifest(manifest)
    }
}
