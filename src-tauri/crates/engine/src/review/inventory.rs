use super::*;
use regex::Regex;
use std::sync::LazyLock;

fn known(file: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(nvngx|_nvngx|sl\.|libxess|amd_fidelityfx|ffx_fsr|renodx|dlss5|reshade|optiscaler|rtxmfg|mfgunlocker|(dxgi|d3d\d+|opengl32|dinput8|winmm|version)\.dll$)"
    ).unwrap()
    });
    PATTERN.is_match(file)
}
fn proxy(file: &Path) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(version|winmm|dinput8|dxgi|d3d(8|9|10|11|12)|ddraw|opengl32|dbghelp|dbgcore|winhttp)\.dll$"
    ).unwrap()
    });
    PATTERN.is_match(name(file))
}
pub(super) fn kit(file: &Path) -> bool {
    matches!(
        name(file).to_ascii_lowercase().as_str(),
        "dxgi.dll" | "nvngx_dlssnr.dll" | "optiscaler.ini"
    )
}
fn kit_receipt(tx: &Transaction, dir: &Path) -> Result<Vec<PathBuf>> {
    let file = dir.join(".rtx-fg-runtimes/yanyun-nr/ownership.json");
    tx.relative(&file)?;
    if !file.try_exists()? {
        return Ok(vec![]);
    }
    ensure!(file.metadata()?.len() <= 128 * 1024, "invalid size");
    let record = read_json(&file, Value::Null)?;
    let in_folder =
        |p: &Path| p.is_absolute() && p.parent().is_some_and(|f| path_key(f) == path_key(dir));
    let game = path(&record["game"]);
    ensure!(
        record["schema"] == 1
            && record["kind"] == "yanyun-nr"
            && record.get("complete").is_none_or(Value::is_boolean)
            && path(&record["directory"]).is_absolute()
            && path_key(path(&record["directory"])) == path_key(dir)
            && in_folder(game)
            && matches!(
                name(game).to_ascii_lowercase().as_str(),
                "wwm.exe" | "yysls.exe"
            )
            && (1..=3).contains(&rows(&record["entries"]).len()),
        "invalid ownership"
    );
    let mut seen = HashSet::new();
    let mut files = vec![];
    let digest = |v: &Value| digest_id(&text(v).to_ascii_lowercase());
    for item in rows(&record["entries"]) {
        let f = path(&item["path"]);
        ensure!(
            in_folder(f)
                && kit(f)
                && digest(&item["installed"])
                && ["previous", "original"]
                    .iter()
                    .all(|key| item[*key].is_null() || digest(&item[*key]))
                && seen.insert(path_key(f)),
            "invalid ownership"
        );
        files.push(f.to_owned());
    }
    Ok(files)
}
fn owners(tx: &Transaction, folders: &[PathBuf]) -> BTreeMap<String, (PathBuf, &'static str)> {
    let mut result = BTreeMap::new();
    for dir in folders.iter().collect::<HashSet<_>>() {
        let (files, label) = match kit_receipt(tx, dir) {
            Ok(files) => (files, "RTXManager 燕云套件"),
            Err(_) => (
                ["dxgi.dll", "nvngx_dlssnr.dll", "OptiScaler.ini"]
                    .iter()
                    .map(|n| dir.join(n))
                    .collect(),
                "RTXManager 燕云套件归属记录待核对",
            ),
        };
        for file in files {
            result.insert(path_key(&file), (file, label));
        }
    }
    result
}
pub(super) fn feature(file: &Path) -> Option<&'static str> {
    match name(file).to_ascii_lowercase().as_str() {
        "nvngx_dlss.dll" => Some("sr"),
        "nvngx_dlssg.dll" => Some("fg"),
        "nvngx_dlssd.dll" => Some("rr"),
        "nvngx_dlssnr.dll" => Some("nr"),
        "sl.dlss_g.dll" => Some("sl-fg"),
        _ => None,
    }
}
pub fn feature_mismatch(file: &Path) -> bool {
    feature(file).is_some_and(|feature| !Version::open(file).matches_nvidia(feature))
}
pub fn route_hashes(manifest: &Value) -> HashMap<String, &Value> {
    let mut pinned = HashMap::new();
    for (obj, field) in [
        ("encore", "files"),
        ("encore", "reusedFiles"),
        ("optiscaler", "fixedFiles"),
        ("graphicsRoute", "files"),
        ("performanceMonitor", "files"),
    ] {
        pinned.extend(map_entries(&manifest[obj][field]));
    }
    pinned
}
pub fn native_targets(scan: &Value, manifest: &Value) -> HashSet<String> {
    let mut targets = HashSet::new();
    let chosen = &scan["chosen"];
    if chosen["bitness"] != 64
        || chosen["hasOptiScalerConfig"] == true
        || !matches!(text(&manifest["route"]), "" | "native")
        || !text(&manifest["mfg"]["backend"]).is_empty()
        || ["mfg", "neuralRendering"]
            .iter()
            .any(|k| !matches!(text(&manifest[*k]["mode"]), "" | "off"))
    {
        return targets;
    }
    let Some(bin) = path(&chosen["path"]).parent() else {
        return targets;
    };
    if [
        "renodx-mfgunlock.addon64",
        "renodx-dlss5.addon64",
        "renodx-dlss.addon64",
        "dlss5-feed.cfg",
        "MFGUnlocker.asi",
        "OptiScaler/plugins/MFGUnlocker.asi",
        "RTXMFG-Universal.json",
        "MFG-Unlocker/RTXMFG-Universal.json",
        "rtx-encore.jsonc",
        "dlssg_sm86.ini",
    ]
    .iter()
    .any(|n| bin.join(n).exists())
    {
        return targets;
    }
    for item in rows(&scan["dlssFiles"]) {
        let file = path(&item["path"]);
        let Some(f @ ("fg" | "rr" | "sr")) = feature(file) else {
            continue;
        };
        if item["featureMismatch"] == true
            || item["bitness"] != 64
            || (item["xeMfgNgxDx12"] != f && item["xeMfgNgxVk"] != f)
            || key(text(&item["rel"])).split('\\').any(|p| {
                matches!(
                    p,
                    "optiscaler" | "host64" | "dlssg_sm86" | "rtxmfg-xess" | "_dlss5_backup"
                )
            })
            || !Version::open(file).mentions("NVIDIA")
        {
            continue;
        }
        targets.insert(path_key(file));
    }
    targets
}
pub fn candidate_files(
    tx: &Transaction,
    scan: &Value,
    manifest: &Value,
    accept: impl Fn(&str) -> bool,
) -> Result<Vec<PathBuf>> {
    let mut files = vec![];
    let mut seen = HashSet::new();
    let mut add = |file: PathBuf| -> Result<()> {
        tx.relative(&file)?;
        if seen.insert(path_key(&file)) {
            files.push(file);
        }
        Ok(())
    };
    for item in rows(&scan["dlssFiles"]) {
        add(path(&item["path"]).to_owned())?;
    }
    for rel in rows(&manifest["added"])
        .iter()
        .chain(rows(&manifest["replaced"]).iter().map(|x| &x["rel"]))
    {
        add(tx.safe(text(rel))?)?;
    }
    if let Some(base) = path(&scan["chosen"]["path"]).parent() {
        for folder in [
            base.to_owned(),
            base.join("host64"),
            base.join("OptiScaler/plugins"),
        ] {
            if !tx.exists(&folder) {
                continue;
            }
            tx.relative(&folder.join(".component-check"))?;
            for item in tx.read_dir(&folder)? {
                if accept(name(&item)) {
                    add(item)?;
                }
            }
        }
    }
    Ok(files)
}

impl Review {
    pub fn inventory(&self, dir: &Path) -> Result<Value> {
        self.inventory_with(dir, &mut Pass::default(), None, true, &[])
    }
    pub(super) fn inventory_with(
        &self,
        dir: &Path,
        pass: &mut Pass,
        recovered: Option<&Value>,
        include_targets: bool,
        planned: &[PathBuf],
    ) -> Result<Value> {
        check_game(dir)?;
        let record = self.read(dir)?;
        let tx = Transaction::begin_restore(dir, true)?;
        let current;
        let manifest = if let Some(value) = recovered {
            value
        } else {
            current = tx.active_manifest()?.unwrap_or_default();
            &current
        };
        let installed = manifest["game"]["exe"]
            .as_str()
            .filter(|n| !n.is_empty())
            .map(|rel| tx.safe(rel))
            .transpose()?;
        let scan = inspection::scan_game(dir, installed.as_deref());
        let chosen = &scan["chosen"];
        let exe = chosen["path"].as_str().map(Path::new);
        let bin = exe.and_then(Path::parent);
        let pins = route_hashes(manifest);
        let native = if include_targets {
            native_targets(&scan, manifest)
        } else {
            HashSet::new()
        };
        let mut files = BTreeMap::new();
        let mut candidates = HashSet::new();
        for file in candidate_files(&tx, &scan, manifest, known)? {
            if file.exists() && !file.is_file() {
                continue;
            }
            let k = path_key(&file);
            candidates.insert(k.clone());
            files.insert(k, file);
        }
        let mut scan_roles = HashMap::new();
        for group in ["dlssFiles", "streamlineFiles", "upscalerFiles"] {
            for row in rows(&scan[group]) {
                let file = path(&row["path"]);
                tx.relative(file)?;
                let k = path_key(file);
                files.insert(k.clone(), file.to_owned());
                scan_roles.insert(k, row["featureMismatch"] == true);
            }
        }
        for (rel, _) in entries(&record["receipts"]).chain(entries(&record["lock"]["files"])) {
            let file = tx.safe(rel)?;
            files.insert(path_key(&file), file);
        }
        let mut folders = planned.to_vec();
        folders.extend(bin.map(Path::to_owned));
        let mut kit_folders = folders.clone();
        kit_folders.extend(
            files
                .values()
                .filter(|f| kit(f))
                .filter_map(|f| f.parent().map(Path::to_owned)),
        );
        let kits = owners(&tx, &kit_folders);
        for (id, (file, _)) in &kits {
            tx.relative(file)?;
            let normalized = Path::new(id)
                .strip_prefix(path_key(dir))
                .context("无效的组件路径")?;
            files
                .entry(id.clone())
                .or_insert_with(|| dir.join(normalized));
        }
        folders.extend(
            files
                .values()
                .filter_map(|p| p.parent().map(Path::to_owned)),
        );
        let mut rhi = HashMap::new();
        for item in foreign::rhi_custom_dlls(dir, &folders, foreign::local_app_data().as_deref()) {
            let file = path(&item["file"]);
            tx.relative(file)?;
            files.insert(path_key(file), file.into());
            rhi.insert(path_key(file), item);
        }
        let game_root = include_targets
            .then(|| wuwa::game_root_from(dir, [installed.as_deref(), exe]))
            .flatten();
        let protected = wuwa::protected_component_files(game_root.as_deref());
        let original: HashMap<_, _> = rows(&manifest["replaced"])
            .iter()
            .map(|r| (key(text(&r["rel"])), r))
            .collect();
        let added: HashSet<_> = rows(&manifest["added"])
            .iter()
            .map(|v| key(text(v)))
            .collect();
        let receipts = map_entries(&record["receipts"]);
        let locks = map_entries(&record["lock"]["files"]);
        let native_file = |row: &Value| {
            let rel = key(text(&row["rel"]));
            let id = path_key(path(&row["path"]));
            chosen["bitness"] == 64
                && row["bitness"] == 64
                && row["featureMismatch"] != true
                && !added.contains(&rel)
                && !original.contains_key(&rel)
                && !pins.contains_key(&rel)
                && !receipts.contains_key(&rel)
                && !kits.contains_key(&id)
                && !rhi.contains_key(&id)
        };
        let plugins: HashMap<_, _> = rows(&scan["streamlineFiles"])
            .iter()
            .filter(|r| text(&r["name"]).eq_ignore_ascii_case("sl.dlss_nr.dll") && native_file(r))
            .filter_map(|r| {
                let f = path(&r["path"]);
                Some((path_key(f.parent()?), path_key(f)))
            })
            .collect();
        let mut pairs = HashSet::new();
        for item in rows(&scan["dlssFiles"]) {
            let file = path(&item["path"]);
            if text(&item["name"]).eq_ignore_ascii_case("nvngx_dlssnr.dll")
                && native_file(item)
                && let Some(plugin) = file.parent().and_then(|p| plugins.get(&path_key(p)))
            {
                pairs.insert(path_key(file));
                pairs.insert(plugin.clone());
            }
        }
        let mut proxy_owners = HashMap::new();
        for (route, component) in [
            ("encore", "encore"),
            (text(&manifest["route"]), "graphicsRoute"),
        ] {
            for (rel, sha) in entries(&manifest[component]["files"]) {
                proxy_owners.insert(key(rel), (route, sha));
            }
        }
        let mut result = vec![];
        for (id, file) in files {
            let rel = tx.relative(&file)?;
            let k = key(&rel);
            let info = pass.inspect(&file)?;
            let present = !info.is_null();
            let receipt = receipts.get(&k).copied();
            let lock = locks.get(&k).copied();
            let orig = original.get(&k).copied();
            let owner = kits.get(&id).map(|(_, name)| name.to_string()).or_else(|| {
                rhi.get(&id).map(|item| {
                    let changed =
                        present && !item["sha256"].is_null() && item["sha256"] != info["sha256"];
                    format!(
                        "RHI · {}{}",
                        text(&item["source"]),
                        if changed {
                            "（文件指纹已变化）"
                        } else {
                            ""
                        }
                    )
                })
            });
            let mut backup = Value::Null;
            if let Some(row) = orig {
                let saved = transaction::original_path(dir, manifest, &rel)?;
                if saved.try_exists()? {
                    let version = row["oldVersion"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .or_else(|| Version::open(&saved).number());
                    backup = json!({"version":version});
                }
            }
            let mismatch = present
                && !pins.contains_key(&k)
                && scan_roles
                    .get(&id)
                    .copied()
                    .unwrap_or_else(|| feature_mismatch(&file));
            let mut proxy_route = None;
            let valid_receipt = receipt.filter(|r| present && r["sha256"] == info["sha256"]);
            if present
                && matches!(
                    name(&file).to_ascii_lowercase().as_str(),
                    "dxgi.dll" | "winmm.dll" | "dinput8.dll" | "version.dll"
                )
            {
                if let Some((route, sha)) = proxy_owners.get(&k) {
                    if **sha == info["sha256"] {
                        proxy_route = Some(*route);
                    }
                } else if manifest["route"] == "feeder"
                    && manifest["game"]["bitness"] == 32
                    && bin.is_some_and(|p| path_key(&p.join("winmm.dll")) == id)
                    && added.contains(&k)
                    && valid_receipt.is_some()
                {
                    proxy_route = Some("feeder");
                }
            }
            let product = if present
                && proxy_route.is_none()
                && owner.is_none()
                && !added.contains(&k)
                && orig.is_none()
                && valid_receipt.is_none()
                && proxy(&file)
            {
                foreign::proxy_product(&file)
            } else {
                None
            };
            let source = if let Some(owner) = &owner {
                json!(owner)
            } else if let Some(hint) = product {
                json!(format!("文件标识 · {hint}"))
            } else if let Some(item) = valid_receipt {
                item["source"].clone()
            } else if orig.is_some() {
                json!("游戏原有文件（曾由管理器替换）")
            } else if added.contains(&k) {
                json!("管理器安装记录")
            } else {
                json!("现有文件，来源未记录")
            };
            let bits = if include_targets && present && binary(&rel) {
                Pe::open(&file)
                    .ok()
                    .flatten()
                    .and_then(|p| p.bitness(true, false))
            } else {
                None
            };
            let target = include_targets
                && exe.is_some_and(|e| {
                    installed
                        .as_deref()
                        .is_none_or(|f| path_key(f) == path_key(e))
                })
                && candidates.contains(&id)
                && owner.is_none()
                && !mismatch
                && !pins.contains_key(&k)
                && !protected(&file);
            let mut row = json!({"rel":rel,"scope":"game","name":name(&file),"category":category(&file.to_string_lossy()),
                "present":present,"featureMismatch":mismatch,"selectionTarget":target,"bitness":bits,"source":source,
                "writtenAt":valid_receipt.map(|r|&r["writtenAt"]),"loaded":"unknown","backup":backup,
                "lockState":lock.map(|pin|if pin["sha256"]==info["sha256"]{"match"}else{"drift"})});
            if let Value::Object(info) = info {
                row.as_object_mut().unwrap().extend(info);
            }
            if let Some(owner) = owner {
                row["externalOwner"] = json!(owner);
            }
            if let Some(route) = proxy_route {
                row["proxyRoute"] = json!(route);
            }
            if pairs.contains(&id) {
                row["nativeNeural"] = json!(true);
            }
            if let Some(sha) = pins.get(&k) {
                row["routeSha256"] = (*sha).clone();
            }
            if native.contains(&id) {
                row["nativeRuntimeTarget"] = json!(true);
            }
            if let Some(receipt) = receipt {
                row["receiptSha256"] = receipt["sha256"].clone();
            }
            if let Some(version) = orig
                .and_then(|r| r["newVersion"].as_str())
                .filter(|s| !s.is_empty())
            {
                row["recordedVersion"] = json!(version);
            }
            result.push(row);
        }
        let mut shared_names: BTreeMap<_, _> = entries(&record["lock"]["sharedFiles"])
            .map(|(p, v)| {
                let n = name(Path::new(p));
                (n.to_lowercase(), (n, Some(v)))
            })
            .collect();
        if manifest["vulkanLayer"]["owned"] == true
            && path_key(path(&manifest["vulkanLayer"]["dir"])) == path_key(&self.shared)
        {
            for n in ["ReShade64.dll", "ReShade32.dll"] {
                shared_names.entry(n.to_lowercase()).or_insert((n, None));
            }
        }
        for (n, pin) in shared_names.into_values() {
            let file = safe(&self.shared, n)?;
            let info = pass.inspect(&file)?;
            if info.is_null() && pin.is_none() {
                continue;
            }
            let mut row = json!({"rel":file,"scope":"shared","name":n,"category":"共享 Vulkan 图层","present":!info.is_null(),
                "loaded":"unknown","source":"管理器共享组件；可能供多个游戏使用",
                "lockState":pin.map(|p|if p["sha256"]==info["sha256"]{"match"}else{"drift"})});
            if let Value::Object(info) = info {
                row.as_object_mut().unwrap().extend(info);
            }
            result.push(row);
        }
        result.sort_by(|a, b| {
            crate::library::compare_names(text(&a["category"]), text(&b["category"]), false)
                .then_with(|| {
                    crate::library::compare_names(text(&a["rel"]), text(&b["rel"]), false)
                })
        });
        let mut out = json!({"ok":true,"dir":dir,"rows":result,"lock":record["lock"],"lastApplied":Self::evidence(&record["lastApplied"])});
        if let Some(exe) = exe {
            out["exePath"] = json!(exe);
        }
        Ok(out)
    }
}
