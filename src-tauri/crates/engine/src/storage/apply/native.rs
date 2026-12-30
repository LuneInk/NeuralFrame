//! The ordinary and multipass consumers share SR/NR deployment. Never update
//! a game's existing FG, RR, or Streamline SDK integration on these routes.
use super::*;
use crate::storage::preflight::can_write;

fn payload<'a>(source: &'a Value, name: &str) -> Option<&'a Value> {
    rows(&source["payload"])
        .iter()
        .rev()
        .find(|f| text(&f["name"]).eq_ignore_ascii_case(name))
}
fn runtime_name(file: &Value) -> bool {
    matches!(
        text(&file["name"]).to_ascii_lowercase().as_str(),
        "nvngx_dlss.dll" | "nvngx_dlssnr.dll"
    )
}
fn keep_version(
    current: &Value,
    replacement: &Value,
    rel: &str,
    log: &mut dyn FnMut(Value),
) -> bool {
    if !text(replacement).is_empty() && current == replacement {
        log(json!({"code":"skipSameVersion","params":{"rel":rel,"version":current}}));
        return true;
    }
    if newer_than(text(current), text(replacement)) {
        log(
            json!({"code":"skipNewerVersion","params":{"rel":rel,"version":current,"ours":replacement}}),
        );
        return true;
    }
    false
}

pub fn install_native(
    tx: &mut Transaction,
    scan: &Value,
    config: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let exe = Path::new(text(&config["exePath"]));
    let bin = exe.parent().ok_or(JournalError::Unsafe)?;
    let bits = config["bitness"].as_u64().unwrap_or(64) as u32;
    let source = &config["source"];
    ensure!(can_write(tx, bin), fail("errNoWriteAccess"));
    ensure!(
        source["hasNeuralRendering"] == true,
        fail("errNoNeuralRuntime")
    );
    let multipass = config["route"] == "renodx";
    let addon = Path::new(if multipass {
        text(&source["feeder"]["multipassAddon"])
    } else {
        text(&source["addon"])
    });
    ensure!(!multipass || addon.is_file(), fail("errMultipassMissing"));
    let mut manifest = tx.begin_manifest(exe, text(&config["api"]), false)?;
    manifest["route"] = json!(if multipass { "renodx" } else { "native" });
    if config.get("apiLabel").is_some() {
        manifest["game"]["apiLabel"] = config["apiLabel"].clone()
    }
    // A route switch restores the old files inside this transaction. The
    // scan predates that restore and can still list an old, now absent SR
    // runtime or describe the wrong architecture for a restored original.
    let existing = rows(&scan["dlssFiles"])
        .iter()
        .filter(|f| runtime_name(f))
        .filter_map(|file| {
            let source = tx.effective(Path::new(text(&file["path"])))?;
            let architecture = bitness(&source, true);
            Some((file, source, architecture))
        })
        .collect::<Vec<_>>();
    for (file, actual, architecture) in &existing {
        if *architecture != Some(bits) {
            continue;
        }
        let path = Path::new(text(&file["path"]));
        let role = if text(&file["name"]).eq_ignore_ascii_case("nvngx_dlss.dll") {
            "sr"
        } else {
            "nr"
        };
        if !Version::open(actual).matches_nvidia(role) {
            return Err(JournalError::Rejected(
                "errRuntimeIdentity",
                format!(
                    "DLSS 运行库的组件身份与目标文件名不符：{}",
                    tx.relative(path)?
                ),
            )
            .into());
        }
    }
    retire_old_shader_compiler(tx, &mut manifest, bin, log)?;
    for (file, actual, architecture) in &existing {
        let Some(item) = payload(source, text(&file["name"])) else {
            continue;
        };
        let path = Path::new(text(&file["path"]));
        let src = Path::new(text(&item["path"]));
        let rel = tx.relative(path)?;
        if *architecture != Some(bits) || bitness(src, true) != Some(bits) {
            log(json!({"code":"skipRuntimeArchitecture","params":{"rel":rel}}));
            continue;
        }
        let current = json!(Version::open(actual).number());
        if keep_version(&current, &item["version"], &rel, log) {
            continue;
        }
        tx.copy_tracked(
            &mut manifest,
            src,
            path,
            &json!({"oldVersion":current,"newVersion":item["version"]}),
        )?;
        log(json!({"code":"replaced","params":{"rel":rel,"from":current,"to":item["version"]}}));
    }
    let mut beside = vec!["nvngx_dlssnr.dll"];
    if config["addMissingDlss"] == true
        && !existing.iter().any(|(f, _, architecture)| {
            text(&f["name"]).eq_ignore_ascii_case("nvngx_dlss.dll") && *architecture == Some(bits)
        })
    {
        beside.push("nvngx_dlss.dll")
    }
    for name in beside {
        let Some(item) = payload(source, name) else {
            continue;
        };
        let src = Path::new(text(&item["path"]));
        ensure!(
            bitness(src, true) == Some(bits),
            fail("errReShadeArchitecture")
        );
        let dest = child(bin, name)?;
        let rel = tx.relative(&dest)?;
        if let Some(actual) = tx.effective(&dest) {
            ensure!(
                bitness(&actual, true) == Some(bits),
                fail("errRuntimeArchitecture")
            );
            let current = json!(Version::open(&actual).number());
            if current == item["version"] {
                log(json!({"code":"skipSameVersion","params":{"rel":rel,"version":current}}));
                continue;
            }
            if keep_version(&current, &item["version"], &rel, log) {
                continue;
            }
            log(
                json!({"code":"replaced","params":{"rel":rel,"from":current,"to":item["version"]}}),
            );
        } else {
            log(json!({"code":"added","params":{"rel":rel,"version":item["version"]}}));
        }
        tx.copy_tracked(
            &mut manifest,
            src,
            &dest,
            &json!({"newVersion":item["version"]}),
        )?;
    }
    if multipass {
        install_multipass_streamline(
            tx,
            bin,
            bits,
            scan,
            rows(&source["payload"]),
            &mut manifest,
            log,
        )?
    }
    let mut names = Vec::new();
    if let Some(name) = addon.file_name().and_then(|s| s.to_str()) {
        set_aside_rivals(tx, &mut manifest, bin, name, log)?;
        tx.copy_tracked(
            &mut manifest,
            addon,
            &child(bin, name)?,
            &json!({"kind":"addon","newVersion":Version::open(addon).number()}),
        )?;
        names.push(name);
        log(json!({"code":"addonInstalled","params":{"name":name}}));
    }
    host::classic(tx, &mut manifest, config, bin, bits, log)?;
    if config["route"] == "native" {
        for companion in rows(&config["companions"]) {
            let path = Path::new(text(companion));
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or(JournalError::Unsafe)?;
            tx.copy_tracked(
                &mut manifest,
                path,
                &child(bin, name)?,
                &json!({"kind":"addon"}),
            )?;
            names.push(name);
        }
    }
    enable_addon_in_ini(
        tx,
        bin,
        &names,
        &mut manifest,
        Path::new(text(&source["payloadRoot"])),
        log,
    )?;
    if multipass {
        let sr = existing
            .iter()
            .any(|(f, _, _)| text(&f["name"]).eq_ignore_ascii_case("nvngx_dlss.dll"));
        log(json!({"code":"multipassNext","params":{"dlss":if sr{"yes"}else{"no"}}}));
    }
    tx.save_manifest(&manifest)?;
    log(json!({"code":"applyDone","params":{}}));
    Ok(manifest)
}
