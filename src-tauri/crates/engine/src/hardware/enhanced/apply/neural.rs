use super::super::neural::{self, MODEL, RENDERERS};
use super::*;
use crate::{components::Library, library::inspection::scan_source};
use std::collections::HashSet;
const SR: &str = "nvngx_dlss.dll";
const MODEL_CHANGED: &str = "所选神经模型的文件指纹已变化，请重新选择并预览。";

fn normalized(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

pub fn find_game_model(
    tx: &Transaction,
    scan: &Value,
    requested: &str,
    expected: &str,
    excluded: &HashSet<String>,
) -> Result<Option<Value>> {
    let Some(dir) = file(&scan["chosen"]["path"]).and_then(Path::parent) else {
        return Ok(None);
    };
    let target = if scan["chosen"]["bitness"] == 32 {
        dir.join("host64")
    } else {
        dir.to_owned()
    };
    for path in neural::model_paths(scan, dir, &target) {
        if excluded.contains(&normalized(&path)) {
            continue;
        }
        let candidate = tx.safe(&tx.relative(&path)?)?;
        let Some(backing) = tx.effective(&candidate) else {
            continue;
        };
        let mut model = models::inspect(&backing, false);
        if model["valid"] == true
            && models::matches(&model, requested)
            && (expected.is_empty() || model["sha256"] == expected)
        {
            model["id"] = model["modelId"].clone();
            model["filePath"] = json!(candidate);
            model["availableOnDisk"] = true.into();
            model["installedSource"] = true.into();
            return Ok(Some(model));
        }
    }
    Ok(None)
}

struct Selection {
    source: PathBuf,
    id: Value,
    binary: Value,
    compatibility: Value,
    installed: bool,
    files: Value,
}

fn compatibility_error(value: Value) -> anyhow::Error {
    Failure(json!({"ok":false,"code":"errModelGpuIncompatible","message":value["reason"],"compatibility":value})).into()
}

impl Selection {
    fn select(
        tx: &Transaction,
        scan: &Value,
        options: &Value,
        mode: &str,
        id: &str,
        expected: &str,
    ) -> Result<Self> {
        let gpu = string(&options["gpuName"]);
        let models = models::list(
            file(&options["payloadDir"]),
            file(&options["userDataDir"]),
            gpu,
        )?;
        let available = |v: &&Value| v["availableOnDisk"] == true;
        let selected = if !id.is_empty() {
            let local = models.iter().filter(available).find(|m| {
                models::matches(m, id) && (expected.is_empty() || m["sha256"] == expected)
            });
            match local {
                Some(row) => Some(row.clone()),
                None => find_game_model(tx, scan, id, expected, &HashSet::new())?,
            }
        } else if mode == "latest_compatible" {
            let mut rows = models.iter().filter(available);
            rows.clone()
                .find(|m| m["id"] == "310.8.SF-v2")
                .or_else(|| rows.clone().find(|m| m["compatStatus"] == "verified"))
                .or_else(|| rows.find(|m| m["compatStatus"] == "experimental"))
                .cloned()
        } else if mode == "legacy" {
            models
                .iter()
                .filter(available)
                .find(|m| {
                    matches!(
                        string(&m["role"]),
                        "legacy" | "legacy_blackwell" | "stock_blackwell"
                    ) && m["compatStatus"] != "incompatible"
                })
                .cloned()
        } else {
            None
        };
        let Some(model) = selected.filter(|m| file(&m["filePath"]).is_some()) else {
            let entry = models::catalog().iter().find(|m| m["id"] == id);
            if let Some(record) = entry
                && options["allowIncompatibleGpu"] != true
            {
                let compatibility = models::compatibility(record, gpu);
                if compatibility["status"] == "incompatible" {
                    return Err(compatibility_error(compatibility));
                }
            }
            let message = if let Some(entry) =
                entry.filter(|m| !string(&m["downloadId"]).is_empty())
            {
                format!("请先在模型库中将 {} 下载入库。", string(&entry["version"]))
            } else {
                format!(
                    "所选模型 ({}) 尚未入库。请在模型库下载，或在「组件库 → 导入」中选择 nvngx_dlssnr.dll。",
                    if id.is_empty() { mode } else { id }
                )
            };
            return Err(rejected("errModelNotOnDisk", message));
        };
        let source = PathBuf::from(string(&model["filePath"]));
        let path = tx
            .effective(&source)
            .ok_or_else(|| rejected("errInvalidNeuralModel", MODEL_CHANGED))?;
        let binary = models::inspect(&path, true);
        if binary["sha256"] != model["sha256"]
            || (!expected.is_empty() && binary["sha256"] != expected)
        {
            return Err(rejected("errInvalidNeuralModel", MODEL_CHANGED));
        }
        if binary["valid"] != true {
            return Err(rejected(
                "errInvalidNeuralModel",
                binary["reason"].as_str().unwrap_or("模型文件校验未通过"),
            ));
        }
        let compatibility = models::compatibility(&binary, gpu);
        if compatibility["compatible"] != true && options["allowIncompatibleGpu"] != true {
            return Err(compatibility_error(compatibility));
        }
        Ok(Self {
            source,
            id: model["id"].clone(),
            binary,
            compatibility,
            installed: model["installedSource"] == true,
            files: json!({}),
        })
    }
    fn reuse(
        &mut self,
        tx: &mut Transaction,
        manifest: &Value,
        path: &Path,
        optional: bool,
    ) -> Result<()> {
        let rel = tx.relative(path)?;
        let rep = ownership::replaced(manifest, &rel);
        let owned = rep.is_some() || ownership::added(manifest, &rel);
        let key = rel.to_lowercase();
        if owned && (self.files.get(&key).is_some() || rep.is_none_or(|r| !component_kind(r))) {
            self.files[key] = self.binary["sha256"].clone();
        }
        tx.purpose(
            path,
            if !owned {
                "reuse"
            } else if optional {
                "optional"
            } else {
                "required"
            },
        );
        Ok(())
    }
    fn copy(
        &mut self,
        tx: &mut Transaction,
        manifest: &mut Value,
        path: &Path,
        optional: bool,
    ) -> Result<()> {
        if optional {
            tx.purpose(path, "optional");
        }
        tx.copy_tracked(
            manifest,
            &self.source,
            path,
            &json!({"kind":"runtime","runtimeBitness":64,
            "newVersion":self.binary["version"],"fixedSource":optional||self.installed}),
        )?;
        self.files[tx.relative(path)?.to_lowercase()] = self.binary["sha256"].clone();
        if self.installed && tx.digest(path)? != self.binary["sha256"] {
            return Err(rejected("errInvalidNeuralModel", MODEL_CHANGED));
        }
        Ok(())
    }
    fn same_model(&self, tx: &Transaction, path: &Path) -> bool {
        tx.effective(path)
            .is_some_and(|p| models::inspect(&p, true)["sha256"] == self.binary["sha256"])
    }
}

fn component_kind(row: &Value) -> bool {
    matches!(
        string(&row["kind"]),
        "component-library" | "component-rollback"
    )
}

fn legacy(rel: &str) -> bool {
    matches!(
        ownership::file_name(rel).to_ascii_lowercase().as_str(),
        MODEL
            | "nvngx.dll"
            | "_nvngx.dll"
            | "renodx-dlss5.addon64"
            | "renodx-dlss.addon64"
            | "dlss5-feed.addon32"
            | "dlss5-feed.addon64"
    )
}

fn disable_files(
    tx: &mut Transaction,
    scan: &Value,
    manifest: &mut Value,
    dir: &Path,
    target: &Path,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    if manifest["route"] == "renodx" {
        storage::apply::release_multipass_streamline(tx, dir, manifest, log)?;
    }
    let mut sr = ownership::sr_files(tx, manifest)?;
    let names = sr
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys().cloned())
        .collect::<Vec<_>>();
    for rel in names {
        ensure!(
            ownership::file_name(&rel).eq_ignore_ascii_case(SR),
            "无效的 DLSS 超分备份记录：{rel}"
        );
        ownership::adopt_component(tx, manifest, &mut sr, &rel)?;
        Layer::Sr.release(tx, manifest, &mut sr, &rel)?;
    }
    manifest["neuralSrFiles"] = sr;
    let opti = manifest["route"] == "optiscaler";
    let dest = target.join(MODEL);
    let mut paths = vec![dest.clone()];
    if !opti {
        paths.extend(
            [
                MODEL,
                RENDERERS[0],
                RENDERERS[1],
                "dlss5-feed.addon64",
                "dlss5-feed.addon32",
            ]
            .map(|name| dir.join(name)),
        );
        paths.extend(RENDERERS.map(|name| target.join(name)));
        for item in items(&scan["dlssFiles"]) {
            let Some(path) = file(&item["path"]) else {
                continue;
            };
            match string(&item["name"]).to_ascii_lowercase().as_str() {
                MODEL => paths.push(path.into()),
                SR if item["featureMismatch"] != true => paths.push(path.with_file_name(MODEL)),
                "nvngx.dll" | "_nvngx.dll"
                    if ownership::replaced(manifest, &relative(tx.root(), path)).is_some() =>
                {
                    paths.push(path.into())
                }
                _ => {}
            }
        }
    }
    for rel in
        ownership::files(manifest).filter(|s| ownership::file_name(s).eq_ignore_ascii_case(MODEL))
    {
        let path = tx.safe(rel)?;
        if !opti || normalized(&path) == normalized(&dest) {
            paths.push(path);
        }
    }
    let mut visited = HashSet::new();
    for path in paths {
        if !visited.insert(normalized(&path)) {
            continue;
        }
        let rel = tx.relative(&path)?;
        let rep = ownership::replaced(manifest, &rel);
        if rep.is_none() && !ownership::added(manifest, &rel) {
            continue;
        }
        let key = rel.to_lowercase();
        let nr = &manifest["neuralRendering"];
        if ownership::file_name(&rel).eq_ignore_ascii_case(MODEL)
            && ((nr["modelFiles"].is_object() && nr["modelFiles"].get(&key).is_none())
                || (string(&nr["sha256"]).is_empty() && rep.is_some_and(component_kind)))
        {
            continue;
        }
        storage::restore::check_consumer(tx, manifest, &rel, rep, true)?;
        ownership::check_model(tx, manifest, &rel, rep)?;
        let code = if rep.is_some() {
            Some("neuralModelRestoredOriginal")
        } else if tx.exists(&path) {
            Some("neuralModelDisabled")
        } else {
            None
        };
        tx.restore_tracked(manifest, &rel)?;
        if let Some(code) = code {
            log(json!({"code":code,"params":{"rel":rel}}));
        }
        if let Some(map) = manifest
            .get_mut("neuralConsumers")
            .and_then(Value::as_object_mut)
        {
            map.remove(&key);
        }
    }
    optiscaler::shared::configure_neural(tx, manifest, &dir.join("OptiScaler.ini"), false)?;
    Ok(())
}

pub(crate) fn budget_changed(previous: &Value, options: &Value, tier: &str) -> bool {
    let old = previous["resourceTier"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| policy::legacy_tier(&previous["hardwareProfile"]));
    let auto = string(&options["autoResourceTier"]);
    let prior = previous["resourcePreset"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            old.filter(|&s| !auto.is_empty() && s != auto)
                .unwrap_or("auto")
        });
    old.is_some_and(|s| s != tier)
        || (!string(&options["resourcePreset"]).is_empty() && options["resourcePreset"] != prior)
}

fn configure(
    tx: &mut Transaction,
    scan: &Value,
    manifest: &mut Value,
    options: &Value,
    target: &Path,
    tier: &str,
) -> Result<()> {
    let host = scan["chosen"]["bitness"] == 32;
    let feeder = host || manifest["route"] == "feeder";
    let native = !feeder
        && items(&scan["streamlineFiles"])
            .iter()
            .any(|row| row["featureMismatch"] != true && row["bitness"] == 64);
    let config = target.join("ReShade.ini");
    let mut text = read(tx, &config)?;
    const SECTION: &str = "RenoDX.DLSS5";
    if !native && !feeder {
        text = ini::edit_field(&text, SECTION, "EnableHooks", None, &mut vec![]);
    }
    let previous =
        if manifest["neuralRendering"].is_null() && string(&options["resourcePreset"]).is_empty() {
            &*manifest
        } else {
            &manifest["neuralRendering"]
        };
    let changed = budget_changed(previous, options, tier);
    let full = tier == "full";
    let mut set = |section: &str, key: &str, value: &str| {
        if options["resetNeuralTuning"] == true
            || ini::get(&text, section, key).is_none()
            || matches!(
                key,
                "ConfigVersion" | "EnableHooks" | "NeuralUplift" | "NREnableUpscaling"
            )
            || (host && key == "NRToggleKey")
            || (changed
                && matches!(
                    key,
                    "NRFollowInputRes" | "NRResolutionScale" | "NRMaxWorksets"
                ))
        {
            text = ini::set(&text, section, key, value);
        }
    };
    set("OVERLAY", "UiLanguage", "zh-Hans");
    set("ADDON", "AddonPath", ".\\");
    set("RenoDX DLSS", "NRPasses", "1");
    set(SECTION, "ConfigVersion", "7");
    if feeder {
        set(SECTION, "EnableHooks", "2");
        set(SECTION, "NREnableUpscaling", "0");
    } else if native {
        set(SECTION, "EnableHooks", "1");
    }
    for (key, value) in [
        ("NeuralUplift", "1"),
        ("NRAutoMask", "0"),
        ("NRChainedHistory", "1"),
        ("NRChromaClamp", "1"),
        ("NRCodecMode", "2"),
        ("NRColorStrength", "1"),
        ("NRDepthMode", "0"),
        ("NRDetailStability", "0"),
        ("NRDiffuseWhiteNits", "203"),
        ("NRFollowInputRes", "0"),
        ("NRGlobalTone", "1"),
        ("NRGpuTimers", "0"),
        ("NRIntensity", "1"),
        ("NRLinearUnitNits", "0"),
        ("NRLocalStructure", "1"),
        ("NRLocalTone", "1"),
        ("NRLookMode", "0"),
        ("NRLookUpsample", "1"),
        ("NRMaxWorksets", if full { "8" } else { "4" }),
        ("NRMVecScaleX", "1"),
        ("NRMVecScaleY", "1"),
        ("NRNormAttackStops", "4"),
        ("NRNormGovernor", "2"),
        ("NRNormReleaseStops", "0.5"),
        ("NRNormSlewStops", "0.02"),
        ("NRPaperWhiteScale", "2.5375"),
        ("NRPasses", "1"),
        ("NRPQCalibration", "1"),
        ("NRPreset", "0"),
        ("NRPreUpscale", "0"),
        ("NRProxyAnchor", "4"),
        ("NRResolutionScale", if full { "1" } else { "0.75" }),
        ("NRResponse", "1"),
        ("NRScreenshotKey", "116"),
        ("NRSkinIndependent", "1"),
        ("NRSkinStructure", "-1"),
        ("NRSourceEncoding", "0"),
        ("NRSourcePrimaries", "0"),
        ("NRStyle", "0"),
        ("NRToggleKey", if host { "0" } else { "117" }),
        ("NRTransferMode", "0"),
        ("NRTransferStrength", "1"),
        ("NRUICorrection", "0"),
        ("NRHookPoint", "0"),
        ("UiLanguage", "zh-Hans"),
    ] {
        set(SECTION, key, value);
    }
    write_ini(tx, manifest, &config, &text)
}

struct Locations<'a> {
    exe: &'a Path,
    dir: &'a Path,
    bits: u32,
    target: PathBuf,
}

impl Locations<'_> {
    fn install_stack(
        &self,
        tx: &mut Transaction,
        scan: &Value,
        manifest: &mut Value,
        options: &Value,
        model: &mut Selection,
        log: &mut dyn FnMut(Value),
    ) -> Result<()> {
        let Some(payload) = file(&options["payloadDir"]) else {
            return Ok(());
        };
        let sr = stack_dir(options).expect("payload directory").join(SR);
        if tx.exists(&sr) {
            let dest = self.target.join(SR);
            let mut records = manifest["neuralSrFiles"].clone();
            install_provider(tx, manifest, &mut records, &sr, &dest, Layer::Sr, log)?;
            let mut visited = HashSet::from([normalized(&self.target)]);
            for item in items(&scan["dlssFiles"]) {
                if item["featureMismatch"] == true
                    || !string(&item["name"]).eq_ignore_ascii_case(SR)
                    || item["bitness"] != 64
                    || string(&item["version"]).trim().starts_with("1.")
                {
                    continue;
                }
                let Some(path) = file(&item["path"]) else {
                    continue;
                };
                let path = tx.safe(&tx.relative(path)?)?;
                if normalized(&path) != normalized(&dest) && tx.exists(&path) {
                    install_provider(tx, manifest, &mut records, &sr, &path, Layer::Sr, log)?;
                }
                let Some(dir) = path.parent() else { continue };
                if tx.is_dir(dir) && visited.insert(normalized(dir)) {
                    let deep = dir.join(MODEL);
                    if model.installed && model.same_model(tx, &deep) {
                        model.reuse(tx, manifest, &deep, false)?;
                    } else {
                        model.copy(tx, manifest, &deep, false)?;
                    }
                }
            }
            manifest["neuralSrFiles"] = records;
        }
        if manifest["route"] == "feeder" {
            let folder = if stack(options) == MODERN {
                "enhanced/feeder-1.19.0"
            } else {
                "feeder"
            };
            let name = if self.bits == 32 {
                "dlss5-feed.addon32"
            } else {
                "dlss5-feed.addon64"
            };
            let addon = payload.join(folder).join(name);
            if tx.exists(&addon) {
                tx.copy_tracked(
                    manifest,
                    &addon,
                    &self.dir.join(name),
                    &json!({"kind":"feeder","newVersion":ownership::version(tx,&addon)}),
                )?;
            }
        }
        Ok(())
    }
    fn disable(
        &self,
        tx: &mut Transaction,
        scan: &Value,
        manifest: &mut Value,
        options: &Value,
        id: &str,
        log: &mut dyn FnMut(Value),
    ) -> Result<Value> {
        let nr = &manifest["neuralRendering"];
        let inactive = nr["mode"] == "off";
        let unclaimed = !nr.is_object()
            && !items(&manifest["added"]).iter().any(|v| legacy(string(v)))
            && !items(&manifest["replaced"])
                .iter()
                .any(|v| legacy(string(&v["rel"])) && !component_kind(v));
        let prefer = options["rememberNeuralModelOnly"] == true || (inactive && !id.is_empty());
        let present = tx.exists(&self.target.join(MODEL))
            || items(&scan["dlssFiles"])
                .iter()
                .any(|f| string(&f["name"]).eq_ignore_ascii_case(MODEL));
        let preference = prefer
            && (inactive || unclaimed)
            && (!present || neural::status(tx.root(), scan, options)?["mode"] == "off");
        let remembered = if !id.is_empty() {
            Some(id)
        } else if preference {
            nr["rememberedModelId"].as_str().filter(|s| !s.is_empty())
        } else {
            nr["rememberedModelId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| nr["modelId"].as_str().filter(|s| !s.is_empty()))
                .map(models::normalize)
        };
        let mut record = if preference && nr.is_object() {
            nr.clone()
        } else {
            json!({})
        };
        record["mode"] = "off".into();
        record["modelId"] = Value::Null;
        record["rememberedModelId"] = json!(remembered);
        let mut response = json!({"ok":true,"mode":"off","modelId":null});
        if preference {
            response["preferenceOnly"] = true.into();
        } else {
            disable_files(tx, scan, manifest, self.dir, &self.target, log)?;
            record["filesReleased"] = true.into();
        }
        settings(manifest, options, &mut record);
        manifest["neuralRendering"] = record;
        tx.save_manifest(manifest)?;
        Ok(response)
    }
    fn deploy(
        &self,
        tx: &mut Transaction,
        scan: &Value,
        manifest: &mut Value,
        options: &Value,
        model: &mut Selection,
        log: &mut dyn FnMut(Value),
    ) -> Result<()> {
        let dest = self.target.join(MODEL);
        let opti = manifest["route"] == "optiscaler";
        let rel = tx.relative(&dest)?;
        manifest["neuralSrFiles"] = ownership::sr_files(tx, manifest)?;
        model.files = ownership::model_records(tx, manifest, &dest)?;
        if opti
            && tx.is_file(&dest)
            && !nvidia(tx, &dest, "nr")
            && ownership::files(manifest).any(|s| same(s, &rel))
        {
            tx.track_before_write(
                manifest,
                &dest,
                &json!({"kind":"runtime","newVersion":model.binary["version"]}),
                None,
            )?;
            tx.remove(&dest)?;
        }
        let optional = opti
            && optiscaler::release_for(string(&manifest["optiscaler"]["version"]))["optionalModel"]
                == true;
        if normalized(&dest) == normalized(&model.source)
            || ((optional || model.installed) && model.same_model(tx, &dest))
        {
            model.reuse(tx, manifest, &dest, optional)?;
            log(json!({"code":"neuralModelKept","params":{"rel":rel}}));
        } else {
            model.copy(tx, manifest, &dest, optional)?;
            log(
                json!({"code":"neuralModelInstalled","params":{"id":model.id,"version":model.binary["version"]}}),
            );
        }
        optiscaler::shared::configure_neural(tx, manifest, &self.dir.join("OptiScaler.ini"), true)?;
        if opti {
            return Ok(());
        }
        let multipass = manifest["route"] == "renodx";
        let payload = file(&options["payloadDir"]);
        if !multipass {
            configure(tx, scan, manifest, options, &self.target, tier(options))?;
        } else if let Some(payload) = payload {
            let source = scan_source(payload);
            storage::apply::install_multipass_streamline(
                tx,
                self.dir,
                self.bits,
                scan,
                items(&source["payload"]),
                manifest,
                log,
            )?;
        }
        let consumer = if multipass {
            RENDERERS[1]
        } else {
            RENDERERS[0]
        };
        storage::apply::enable_addon_in_ini(
            tx,
            &self.target,
            &[consumer],
            manifest,
            payload.unwrap_or(Path::new("")),
            log,
        )?;
        self.install_stack(tx, scan, manifest, options, model, log)
    }
}

fn tier(options: &Value) -> &'static str {
    let full = match string(&options["resourceTier"]) {
        "" => matches!(profile(options), "rtx40_desktop" | "rtx50_desktop"),
        value => value == "full",
    };
    if full { "full" } else { "saving" }
}

pub fn apply_neural(
    tx: &mut Transaction,
    scan: &Value,
    manifest: &mut Value,
    options: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let mode = match options["mode"].as_str().unwrap_or("latest_compatible") {
        "oct2026_faster" => "latest_compatible",
        mode => mode,
    };
    let user_data = file(&options["userDataDir"]).unwrap_or(Path::new(""));
    let lib = Library::new(user_data, file(&options["resources"]).unwrap_or(user_data));
    let selection=tx.claim_graphics_model(&lib,&json!({"neuralMode":mode,"neuralModelId":options["modelId"],"neuralModelSha256":options["expectedSha256"]}))?;
    let id = models::normalize(string(&selection["neuralModelId"]));
    let expected = string(&selection["neuralModelSha256"]);
    let (exe, dir, bits) = target(tx, scan, options)?;
    writable(tx, dir)?;
    let locations = Locations {
        exe,
        dir,
        bits,
        target: if bits == 32 {
            dir.join("host64")
        } else {
            dir.to_owned()
        },
    };
    same_target(tx, locations.exe, scan, manifest)?;
    if mode == "off" {
        return locations.disable(tx, scan, manifest, options, id, log);
    }
    if manifest["route"] == "optiscaler" {
        optiscaler::assert_neural_target(tx, scan, manifest)?;
    }
    let mut model = Selection::select(tx, scan, options, mode, id, expected)?;
    locations.deploy(tx, scan, manifest, options, &mut model, log)?;
    let mut record = json!({"mode":mode,"modelId":model.id,"modelVersion":model.binary["version"],
        "sha256":model.binary["sha256"],"modelFiles":model.files,"architectures":model.binary["architectures"],"runtimeStack":stack(options)});
    settings(manifest, options, &mut record);
    record["resourceTier"] = tier(options).into();
    manifest["neuralRendering"] = record;
    tx.save_manifest(manifest)?;
    let mut result = json!({"ok":true,"mode":mode,"modelId":model.id,"version":model.binary["version"],
        "sha256":model.binary["sha256"],"hardwareProfile":profile(options),"resourceTier":tier(options),"compatibility":model.compatibility});
    if !string(&options["resourcePreset"]).is_empty() {
        result["resourcePreset"] = options["resourcePreset"].clone();
    }
    Ok(result)
}
