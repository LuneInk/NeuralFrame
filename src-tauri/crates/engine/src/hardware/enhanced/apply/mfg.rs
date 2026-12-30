use super::super::{
    dlssg,
    mfg::{self, ADDON, ASI, NO_NVIDIA},
    prepare_reshade_host,
};
use super::*;
use crate::storage::transaction::{original_path, set_installed_hash};

const RENODX: &str = "renodx-mfgunlock";
const FG_DLL: &str = "nvngx_dlssg.dll";
const SECTION: &str = "RenoDX.MFGUnlock";

fn configure(input: &str, count: u32, options: &Value) -> String {
    let ada = crate::hardware::video::architecture(string(&options["gpuName"]))["code"] == "ada";
    let full = match string(&options["resourceTier"]) {
        "" => profile(options) == "rtx40_desktop",
        s => s == "full",
    };
    let hdr = if options["hdrCompatibility"] == true {
        "2"
    } else {
        "0"
    };
    let enabled = if ada { "1" } else { "0" };
    let mut text = ini::set_early_addon(input, ADDON, true);
    if ini::get(&text, "OVERLAY", "UiLanguage").is_none_or(str::is_empty) {
        text = ini::set(&text, "OVERLAY", "UiLanguage", "zh-Hans");
    }
    text = ini::set(&text, "ADDON", "AddonPath", ".\\");
    let mut set = |key: &str, value: &str| text = ini::set(&text, SECTION, key, value);
    set("Enabled", "1");
    set("MaxCount", "4");
    set("ForceMultiplier", &count.to_string());
    set("DynamicMFG", "1");
    set("TemporalFix", enabled);
    set("BlackwellFrameworkKernels", enabled);
    if !ada {
        set("ForceFlipMeteringOff", "0");
    }
    set("ExperimentalAdaptiveQuality", enabled);
    set("AdaptiveQualityProfile", if ada { "2" } else { "0" });
    if !ada || full {
        set("AdaptiveQualityV3StabilityMode", enabled);
        set("AdaptiveQualityV3InpaintMode", enabled);
    }
    set("IntermediateScatterRetention", enabled);
    set("ValidatedWarpBlend", enabled);
    set("BoundaryArtifactMitigationMode", enabled);
    set("RaiseFrameCeiling", "1");
    if ada && full {
        set("LatencyGuardMode", "0");
        set("ReflexModeOverride", "0");
    }
    set("HDRCompatibilityMode", hdr);
    set("QualityGuardMode", hdr);
    set("RuntimeSelectionMode", "1");
    text
}

fn disable(
    tx: &mut Transaction,
    dir: &Path,
    manifest: &mut Value,
    options: &Value,
    files: &mut Value,
) -> Result<Value> {
    for name in [ADDON, ASI] {
        let rel = tx.relative(&dir.join(name))?;
        Layer::Mfg.release(tx, manifest, files, &rel)?;
    }
    let providers = files
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .filter(|s| ownership::file_name(s).eq_ignore_ascii_case(FG_DLL))
        .cloned()
        .collect::<Vec<_>>();
    for rel in providers {
        Layer::Mfg.release(tx, manifest, files, &rel)?;
    }
    let path = dir.join("ReShade.ini");
    if manifest["mfg"]["backend"] == RENODX && tx.exists(&path) {
        let text = ini::set_early_addon(&read(tx, &path)?, ADDON, false);
        write_ini(
            tx,
            manifest,
            &path,
            &ini::set(&text, SECTION, "Enabled", "0"),
        )?;
    }
    optiscaler::shared::configure_asi(tx, manifest, &dir.join("OptiScaler.ini"), None)?;
    let mut record = json!({"mode":"off","multiplier":1,"backend":null});
    settings(manifest, options, &mut record);
    manifest["mfg"] = record;
    tx.save_manifest(manifest)?;
    Ok(
        json!({"ok":true,"mode":"off","multiplier":1,"backend":null,"hardwareProfile":profile(options)}),
    )
}

fn restore_streamline(tx: &mut Transaction, dir: &Path, manifest: &mut Value) -> Result<()> {
    for name in [
        "sl.interposer.dll",
        "sl.common.dll",
        "sl.dlss.dll",
        "sl.dlss_g.dll",
        "sl.reflex.dll",
        "sl.pcl.dll",
    ] {
        let dest = dir.join(name);
        let rel = tx.relative(&dest)?;
        let Some(receipt) = ownership::replaced(manifest, &rel) else {
            continue;
        };
        if string(&receipt["newVersion"]).is_empty()
            || ownership::version(tx, &dest).as_deref() != receipt["newVersion"].as_str()
        {
            continue;
        }
        let backup = original_path(tx.root(), manifest, string(&receipt["rel"]))?;
        let Some(version) = ownership::version(tx, &backup) else {
            continue;
        };
        if !string(&receipt["oldVersion"]).is_empty() && receipt["oldVersion"] != version {
            continue;
        }
        let hash = storage::restore::checked_original_hash(tx, manifest, receipt)?;
        let current = ownership::hash(tx, &dest)?;
        tx.guarded_copy(&backup, &dest, &current, &hash)?;
        if let Some(list) = manifest["replaced"].as_array_mut() {
            list.retain(|row| !same(string(&row["rel"]), &rel));
        }
        set_installed_hash(manifest, &rel, None);
    }
    Ok(())
}

fn providers(
    tx: &mut Transaction,
    scan: &Value,
    manifest: &mut Value,
    options: &Value,
    files: &mut Value,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    let Some(source) = stack_dir(options)
        .map(|dir| dir.join(FG_DLL))
        .filter(|p| tx.exists(p))
    else {
        return Ok(());
    };
    let mut targets = items(&scan["dlssFiles"])
        .iter()
        .filter(|f| {
            f["bitness"] == 64
                && f["featureMismatch"] != true
                && string(&f["name"]).eq_ignore_ascii_case(FG_DLL)
        })
        .filter_map(|v| file(&v["path"]).map(Path::to_owned))
        .collect::<Vec<_>>();
    if targets.is_empty()
        && let Some(exe) = file(&scan["chosen"]["path"])
    {
        targets.push(exe.with_file_name(FG_DLL));
    }
    for dest in targets {
        install_provider(tx, manifest, files, &source, &dest, Layer::Mfg, log)?;
    }
    Ok(())
}

fn source(options: &Value, addon: bool) -> Result<(PathBuf, &'static Value)> {
    let (id, name) = if addon {
        ("renodxAddon", ADDON)
    } else {
        ("asiPlugin", "MFGUnlocker.dll")
    };
    let spec = &models::UNLOCKERS[id];
    let path = file(&options["payloadDir"])
        .map(|p| p.join(string(&spec["relPath"])))
        .filter(|p| p.exists())
        .ok_or_else(|| {
            rejected(
                "errMfgPayloadMissing",
                format!("未找到内置 {name} 组件载荷"),
            )
        })?;
    if storage::sha256(&path)? != spec["sha256"] {
        return Err(rejected(
            "errMfgHashMismatch",
            format!("{name} SHA-256 校验不匹配"),
        ));
    }
    Ok((path, spec))
}

fn plugin_conflict(
    tx: &mut Transaction,
    manifest: &mut Value,
    files: &mut Value,
    path: &Path,
) -> Result<()> {
    let rel = tx.relative(path)?;
    Layer::Mfg.release(tx, manifest, files, &rel)?;
    ensure!(
        !tx.exists(path),
        "已有外部补帧插件，请先在原工具中关闭：{rel}"
    );
    Ok(())
}

struct Plugin<'a> {
    addon: bool,
    count: u32,
    dir: &'a Path,
    options: &'a Value,
}
impl Plugin<'_> {
    fn deploy(
        &self,
        tx: &mut Transaction,
        exe: &Value,
        manifest: &mut Value,
        files: &mut Value,
        log: &mut dyn FnMut(Value),
    ) -> Result<()> {
        let Self {
            addon,
            count,
            dir,
            options,
        } = *self;
        let (source, spec) = source(options, addon)?;
        let payload = file(&options["payloadDir"]).expect("verified payload");
        let reshade = dir.join("ReShade.ini");
        let opti = dir.join("OptiScaler.ini");
        let (name, rival, kind, license) = if addon {
            (ADDON, ASI, "addon", "MFGAdaUnlock-RenoDx-LICENSE.txt")
        } else {
            (ASI, ADDON, "optiscaler-plugin", "MFG-Unlocker-LICENSE.txt")
        };
        plugin_conflict(tx, manifest, files, &dir.join(rival))?;
        if addon {
            optiscaler::shared::configure_asi(tx, manifest, &opti, None)?;
            prepare_reshade_host(tx, exe, manifest, options, log)?;
        } else if manifest["mfg"]["backend"] == RENODX {
            let text = read(tx, &reshade)?;
            let changed = ini::set_early_addon(&text, ADDON, false);
            if text != changed {
                write_ini(tx, manifest, &reshade, &changed)?;
            }
        }
        Layer::Mfg.install(
            tx,
            manifest,
            files,
            &source,
            &dir.join(name),
            &json!({"kind":kind,"newVersion":spec["version"]}),
        )?;
        let license_file = payload.join("enhanced/mfg/licenses").join(license);
        if tx.exists(&license_file) {
            let dest = if addon {
                dir.join(license)
            } else {
                dir.join("OptiScaler/licenses").join(license)
            };
            tx.copy_tracked(manifest, &license_file, &dest, &json!({"kind":"license"}))?;
        }
        if addon {
            let text = configure(&read(tx, &reshade)?, count, options);
            write_ini(tx, manifest, &reshade, &text)?;
            storage::apply::enable_addon_in_ini(tx, dir, &[ADDON], manifest, payload, log)?;
        } else {
            optiscaler::shared::configure_asi(tx, manifest, &opti, Some(count))?;
        }
        Ok(())
    }
}

pub fn apply_mfg(
    tx: &mut Transaction,
    scan: &Value,
    manifest: &mut Value,
    options: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let mode = options["mode"].as_str().unwrap_or("off");
    let count = match mode {
        "off" => 1,
        "x2" => 2,
        "x3" => 3,
        "x4" => 4,
        _ => {
            return Err(rejected(
                "errInvalidMfgMode",
                format!("无效的 MFG 模式: {mode}"),
            ));
        }
    };
    if mode != "off" && options["nvidiaPresent"] == false {
        return Err(rejected("errMfgNvidiaRequired", NO_NVIDIA));
    }
    let (exe, dir, bits) = target(tx, scan, options)?;
    if bits != 64 {
        return Err(rejected(
            "errMfgBitness",
            "NVIDIA DLSS-G 多帧生成仅支持 64 位游戏",
        ));
    }
    writable(tx, dir)?;
    same_target(tx, exe, scan, manifest)?;
    tx.claim_classic_mfg_files(mode)?;
    let mut files = ownership::mfg_files(tx, manifest)?;
    if mode == "off" {
        return disable(tx, dir, manifest, options, &mut files);
    }
    let conflicts = dlssg::conflicts(tx.root(), dir, scan, &Value::Null);
    if let Some(fatal) = conflicts.iter().find(|c| c["severity"] == "error") {
        return Err(Failure(json!({"ok":false,"code":fatal["code"],"message":fatal["message"],"conflicts":conflicts})).into());
    }
    let upgrade = options["upgradeDlssg"] != false;
    let selected = mfg::classic_target_staged(
        &scan["chosen"],
        manifest,
        options["backend"].as_str().unwrap_or("auto"),
        upgrade,
        Some(tx),
    )?;
    if let Some(issue) = selected["issue"].as_str() {
        return Err(rejected("errMfgInput", issue));
    }
    let backend = string(&selected["backend"]);
    let addon = backend == RENODX;
    restore_streamline(tx, dir, manifest)?;
    if upgrade {
        providers(tx, scan, manifest, options, &mut files, log)?;
        if !addon
            && let Some(issue) = mfg::private_issue(
                dir,
                &read(tx, &dir.join("OptiScaler.ini"))?,
                &scan["chosen"],
                false,
                Some(tx),
            )?
        {
            return Err(rejected("errMfgInput", issue));
        }
    }
    Plugin {
        addon,
        count,
        dir,
        options,
    }
    .deploy(tx, &scan["chosen"], manifest, &mut files, log)?;
    let hardware = profile(options);
    log(
        json!({"code":"mfgConfigured","params":{"backend":backend,"mode":mode,"multiplier":count,"hardwareProfile":hardware}}),
    );
    let mut record = json!({"mode":mode,"multiplier":count,"files":files,"backend":backend,"runtimeStack":stack(options),
        "hdrCompatibility":addon&&options["hdrCompatibility"]==true});
    settings(manifest, options, &mut record);
    manifest["mfg"] = record;
    tx.save_manifest(manifest)?;
    let support = mfg::gpu_support(
        &json!({"gpuName":string(&options["gpuName"]),"driverVersion":"","hardwareProfile":hardware}),
        &Value::Null,
    );
    let capability = if support["architecture"]["code"] == "unknown" {
        &json!({"status":"untested","badge":"尚未测试"})
    } else {
        &support["modeBadges"][mode]
    };
    Ok(
        json!({"ok":true,"mode":mode,"multiplier":count,"backend":backend,"runtimeStack":stack(options),"hardwareProfile":hardware,
        "status":capability["status"],"statusBadge":capability["badge"]}),
    )
}
