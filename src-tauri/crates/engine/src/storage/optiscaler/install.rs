//! Install exactly the pinned build. File selection is derived from the
//! verified release layout, independently from the user's picker selection.
mod acceleration;
mod conflicts;
mod settings;
#[cfg(test)]
mod tests;
use super::*;
use crate::{
    hardware::enhanced::ini,
    review::rejected,
    storage::{journal::JournalError, restore::check_opti_files},
};
use anyhow::ensure;
pub use conflicts::check_conflicts;
pub use settings::update;

const FORWARDER: &str = "nvngx.dll_dlssnr.dll";
const SM86_INI: &str = "OptiScaler/dlssg_sm86/dlssg_sm86.ini";
fn conflict(message: impl Into<String>) -> anyhow::Error {
    rejected("errOptiConflict", message)
}
fn payload_error() -> anyhow::Error {
    rejected("errOptiPayload", "OptiScaler 安装包缺失或校验失败。")
}
fn managed(record: &Value, rel: &str) -> bool {
    rows(&record["added"]).iter().any(|v| v == rel)
        || rows(&record["replaced"]).iter().any(|v| v["rel"] == rel)
}
fn matches_staged(tx: &Transaction, file: &Path, item: &Value) -> bool {
    tx.effective(file)
        .is_some_and(|source| matches(&source, item))
}
fn before(tx: &Transaction, file: &Path) -> Result<Value> {
    Ok(if tx.exists(file) {
        json!(tx.digest(file)?)
    } else {
        Value::Null
    })
}

fn configure(input: &str, exe: &Path, off: bool, keep_asi: bool, release: &Value) -> String {
    let mut out = input.to_owned();
    let name = exe.file_name().unwrap_or_default().to_string_lossy();
    for (section, key, value) in [
        ("DlssNr", "Enabled", if off { "false" } else { "true" }),
        ("Log", "LogToFile", "true"),
        ("Log", "LogLevel", "2"),
        ("Spoofing", "Dxgi", "false"),
        (
            "Plugins",
            "LoadAsiPlugins",
            if keep_asi { "true" } else { "false" },
        ),
        ("ProcessFilter", "TargetProcessName", name.as_ref()),
    ] {
        out = ini::set(&out, section, key, value);
    }
    for key in ["Dx12Upscaler", "Dx11Upscaler", "VulkanUpscaler"] {
        let value = ini::get(&out, "Upscalers", key).unwrap_or_default();
        let bridge = key != "Dx12Upscaler";
        if value.is_empty()
            || value == "auto"
            || (bridge && !target::supports_output(key, &value.to_ascii_lowercase(), release))
        {
            out = ini::set(
                &out,
                "Upscalers",
                key,
                if bridge { "ffx_12" } else { "dlss" },
            );
        }
    }
    out
}

struct CopyItem<'a> {
    source: PathBuf,
    target: PathBuf,
    name: String,
    fingerprint: Option<&'a Value>,
    before: Value,
}
fn plan<'a>(
    tx: &Transaction,
    base: &Path,
    dir: &Path,
    api: &str,
    release: &'a Value,
) -> Result<Vec<CopyItem<'a>>> {
    let layout = &release["layout"];
    let hook = hook_for(api);
    let mut result = Vec::new();
    let mut add = |from: &str, to: &str, item: Option<&'a Value>| -> Result<()> {
        let target = child(dir, to)?;
        let before = if item.is_none() || to == hook {
            before(tx, &target)?
        } else {
            Value::Null
        };
        result.push(CopyItem {
            source: child(base, from)?,
            target,
            name: to.to_owned(),
            fingerprint: item,
            before,
        });
        Ok(())
    };
    if let Some(files) = layout["files"].as_array() {
        for file in files {
            let src = text(&file["path"]);
            if src == "OptiScaler.ini" {
                continue;
            }
            let dest = if file["path"] == release["host"]["path"] {
                hook
            } else {
                file["to"].as_str().unwrap_or(src)
            };
            add(src, dest, Some(file))?;
        }
    } else {
        add("OptiScaler.dll", hook, None)?;
        if let Some(name) = layout["forwarder"].as_str() {
            add(name, name, None)?;
        }
        for name in rows(&catalog::PINS["libraries"]) {
            let file = format!("OptiScaler/{}", text(name));
            add(&file, &file, None)?;
        }
        for name in rows(&layout["licenses"]) {
            let name = text(name);
            add(
                &format!("Licenses/{name}"),
                &format!("OptiScaler/licenses/{name}"),
                None,
            )?;
        }
        add(
            layout["gpl"].as_str().unwrap_or("OptiScaler-GPL-3.0.txt"),
            "OptiScaler/licenses/LICENSE.GPL-3.0.txt",
            None,
        )?;
        add(text(&layout["notes"]), "OptiScaler/README-DLSSNR.txt", None)?;
    }
    Ok(result)
}

fn copy_item(
    tx: &mut Transaction,
    manifest: &mut Value,
    item: CopyItem<'_>,
    hook: &str,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    let CopyItem {
        source,
        target,
        name,
        fingerprint,
        before,
    } = item;
    let rel = tx.relative(&target)?;
    let exists = tx.exists(&target);
    if name == SM86_INI && exists {
        ensure!(tx.is_file(&target), conflict(name));
        return Ok(());
    }
    if let Some(expected) = fingerprint {
        if name != SM86_INI {
            manifest["optiscaler"]["fixedFiles"][&rel] = expected["sha256"].clone();
        }
        if exists && name != hook {
            ensure!(
                matches_staged(tx, &target, expected),
                conflict(format!("OptiScaler 配套文件与所选构建不符：{name}"))
            );
            tx.purpose(
                &target,
                if managed(manifest, &rel) {
                    "required"
                } else {
                    "reuse"
                },
            );
            return Ok(());
        }
        tx.purpose(&target, "required");
    }
    let meta =
        json!({"kind":"optiscaler","fixedSource":fingerprint.is_some(),"expectedBefore":before});
    tx.copy_tracked(manifest, &source, &target, &meta)?;
    if let Some(expected) = fingerprint {
        ensure!(matches_staged(tx, &target, expected), payload_error());
    }
    log(json!({"code":"added","params":{"rel":rel}}));
    Ok(())
}

fn valid_model(tx: &Transaction, file: &Path) -> bool {
    tx.effective(file).is_some_and(|file| {
        Pe::open(&file)
            .ok()
            .flatten()
            .and_then(|pe| pe.bitness(true, false))
            == Some(64)
            && Version::open(&file).matches_nvidia("nr")
            && models::inspect(&file, false)["valid"] == true
    })
}
fn source_model(
    tx: &Transaction,
    config: &Value,
    file: &Path,
    off: bool,
) -> Result<Option<PathBuf>> {
    if off {
        return Ok(None);
    }
    if tx.exists(file) {
        ensure!(
            valid_model(tx, file),
            rejected(
                "errInvalidNeuralModel",
                "游戏目录中的 nvngx_dlssnr.dll 不是有效的 x64 神经渲染模型。"
            )
        );
        return Ok(None);
    }
    let model = rows(&config["source"]["payload"])
        .iter()
        .find(|v| text(&v["name"]).eq_ignore_ascii_case("nvngx_dlssnr.dll"))
        .ok_or_else(|| rejected("errNoNeuralRuntime", "errNoNeuralRuntime"))?;
    let source = tx.resolve_source(Path::new(text(&model["path"])), file)?;
    ensure!(
        valid_model(tx, &source),
        rejected(
            "errInvalidNeuralModel",
            "选中的 nvngx_dlssnr.dll 不是有效的 x64 神经渲染模型。"
        )
    );
    Ok(Some(source))
}

pub fn install(tx: &mut Transaction, config: &Value, log: &mut dyn FnMut(Value)) -> Result<Value> {
    let exe = Path::new(text(&config["exePath"]));
    let dir = exe.parent().ok_or(JournalError::Unsafe)?;
    let profile = Path::new(text(&config["userDataDir"]));
    let base = Path::new(text(&config["optiRoot"]));
    let api = text(&config["api"]);
    let release = checked_release(profile, text(&config["optiVersion"]))?;
    let version = text(&release["version"]);
    let model = child(dir, "nvngx_dlssnr.dll")?;
    let file = child(dir, "OptiScaler.ini")?;
    let config_before = before(tx, &file)?;
    let plan = plan(tx, base, dir, api, &release)?;
    verify_cache(base, &release, "payload")?;
    let mut manifest = tx.begin_manifest(exe, api, false)?;
    check_opti_files(tx, &manifest)?;
    let prior = if let Some(s) = config["profile"][tx.relative(&file)?].as_str() {
        s.to_owned()
    } else if tx.exists(&file) {
        ini::decode(&tx.read(&file)?)
    } else {
        String::new()
    };
    let off = match ini::get(&prior, "DlssNr", "Enabled") {
        Some(v) => matches!(v.to_ascii_lowercase().as_str(), "false" | "auto" | "0"),
        None => {
            release["optionalModel"] == true
                || !prior.is_empty()
                || (manifest["route"] == "optiscaler"
                    && manifest["neuralRendering"]["mode"] == "off")
        }
    };
    let existing = tx.exists(&model);
    let src = source_model(tx, config, &model, off)?;
    let forwarder = conflicts::forwarder(tx, dir, &manifest)?;
    let mut receipt = json!({"version":version,"hook":hook_for(api)});
    if release["layout"]["files"].is_array() {
        receipt["fixedFiles"] = acceleration::retain(tx, dir, &manifest["optiscaler"], version)?;
    }
    manifest["route"] = json!("optiscaler");
    manifest["game"]["bitness"] = json!(64);
    manifest["game"]["apiLabel"] = config["apiLabel"].clone();
    manifest["optiscaler"] = receipt;
    if release["layout"]["forwarder"].is_null()
        && let Some(expected) = forwarder
    {
        let dest = child(dir, FORWARDER)?;
        let rel = tx.track_before_write(
            &mut manifest,
            &dest,
            &json!({"kind":"optiscaler","expectedBefore":expected}),
            None,
        )?;
        tx.save_manifest(&manifest)?;
        tx.guarded_remove(&dest, &json!(expected))?;
        log(json!({"code":"forwarderRetired","params":{"rel":rel}}));
    }
    for item in plan {
        copy_item(tx, &mut manifest, item, hook_for(api), log)?;
    }
    if !off && existing {
        let rel = tx.relative(&model)?;
        if release["optionalModel"] == true {
            tx.purpose(
                &model,
                if managed(&manifest, &rel) {
                    "optional"
                } else {
                    "reuse"
                },
            );
        }
        log(json!({"code":"neuralModelKept","params":{"rel":rel}}));
    } else if let Some(source) = src {
        if release["optionalModel"] == true {
            tx.purpose(&model, "optional");
        }
        tx.copy_tracked(
            &mut manifest,
            &source,
            &model,
            &json!({"kind":"runtime","expectedBefore":null}),
        )?;
    }
    let keep = manifest["mfg"]["backend"] == "mfg-unlocker-asi"
        && tx.exists(&dir.join("OptiScaler/plugins/MFGUnlocker.asi"));
    let input = if prior.is_empty() {
        ini::decode(&tx.read(&child(base, "OptiScaler.ini")?)?)
    } else {
        prior
    };
    let configured = configure(&input, exe, off, keep, &release);
    let changed = settings::changed(&configured, &config["optiSettings"], version, api)?;
    acceleration::sync(tx, &mut manifest, config)?;
    tx.write_tracked(
        &mut manifest,
        &file,
        changed.as_bytes(),
        &json!({"kind":"config","expectedBefore":config_before}),
    )?;
    if release["layout"]["forwarder"].is_null() {
        tx.assert_file_state(&child(dir, FORWARDER)?, &Value::Null)?;
    }
    tx.save_manifest(&manifest)?;
    Ok(manifest)
}
