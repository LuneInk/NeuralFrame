//! Operations within the caller's current review transaction. Both a preview
//! and a committed run consume the same input and staged file view.
mod mfg;
mod neural;
use super::{
    compare_versions, file, ini, items,
    ownership::{self, Layer},
    relative, same, string,
};
use crate::{
    hardware::{models, policy},
    pe::Pe,
    review::{Failure, rejected},
    storage::{self, optiscaler, transaction::Transaction},
};
use anyhow::{Result, ensure};
pub use mfg::apply_mfg;
pub(crate) use neural::budget_changed;
pub use neural::{apply_neural, find_game_model};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const MODERN: &str = "oct2026-310.9.16";
const BASELINE: &str = "baseline-310.9.1";

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn target<'a>(
    tx: &Transaction,
    scan: &'a Value,
    options: &Value,
) -> Result<(&'a Path, &'a Path, u32)> {
    let chosen = &scan["chosen"];
    let exe = file(&chosen["path"])
        .ok_or_else(|| rejected("errNoExe", "未在游戏目录中找到可执行文件"))?;
    tx.safe(&tx.relative(exe)?)?;
    if let Some(requested) = file(&options["exePath"])
        && crate::windows_path::key(requested) != crate::windows_path::key(exe)
    {
        return Err(rejected(
            "errSelectedExeMissing",
            "所选游戏程序已不在扫描列表中，请重新选择。",
        ));
    }
    let dir = exe
        .parent()
        .ok_or_else(|| rejected("errNoExe", "未在游戏目录中找到可执行文件"))?;
    Ok((exe, dir, chosen["bitness"].as_u64().unwrap_or(64) as u32))
}

fn writable(tx: &Transaction, dir: &Path) -> Result<()> {
    if !storage::preflight::can_write(tx, tx.root()) || !storage::preflight::can_write(tx, dir) {
        return Err(rejected("errNoWriteAccess", "游戏目录无写入权限"));
    }
    Ok(())
}

fn same_target(tx: &Transaction, exe: &Path, scan: &Value, manifest: &mut Value) -> Result<()> {
    if manifest.is_null() {
        *manifest =
            tx.begin_manifest(exe, scan["chosen"]["api"].as_str().unwrap_or("dxgi"), true)?;
    } else if let Some(previous) = manifest["game"]["exe"].as_str().filter(|v| !v.is_empty())
        && !same(previous, &tx.relative(exe)?)
    {
        return Err(rejected(
            "errPreviewChanged",
            "请先在安装方式中切换到所选游戏程序，再修改图形参数。",
        ));
    }
    Ok(())
}

fn read(tx: &Transaction, path: &Path) -> Result<String> {
    if !tx.exists(path) {
        return Ok(String::new());
    }
    Ok(ini::decode(&tx.read(path)?))
}

fn write_ini(tx: &mut Transaction, manifest: &mut Value, path: &Path, text: &str) -> Result<()> {
    tx.write_tracked(manifest, path, text.as_bytes(), &json!({"kind":"config"}))?;
    Ok(())
}

fn nvidia(tx: &Transaction, path: &Path, role: &str) -> bool {
    tx.effective(path)
        .and_then(|p| Pe::open(&p).ok().flatten())
        .is_some_and(|mut pe| {
            pe.bitness(true, false) == Some(64)
                && crate::library::version::Version::read(&mut pe).matches_nvidia(role)
        })
}

fn profile(options: &Value) -> &str {
    options["hardwareProfile"]
        .as_str()
        .unwrap_or("rtx40_laptop")
}

fn stack(options: &Value) -> &str {
    options["runtimeStack"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(if profile(options) == "rtx50_desktop" {
            MODERN
        } else {
            BASELINE
        })
}

fn stack_dir(options: &Value) -> Option<PathBuf> {
    file(&options["payloadDir"]).map(|base| {
        base.join(if stack(options) == MODERN {
            "enhanced/streamline-2.14.16"
        } else {
            "streamline"
        })
    })
}

fn settings(manifest: &mut Value, options: &Value, record: &mut Value) {
    record["hardwareProfile"] = profile(options).into();
    record["updatedAt"] = now().into();
    manifest["hardwareProfile"] = record["hardwareProfile"].clone();
    if !string(&options["resourcePreset"]).is_empty() {
        record["resourcePreset"] = options["resourcePreset"].clone();
        manifest["resourcePreset"] = options["resourcePreset"].clone();
    }
    if !string(&options["resourceTier"]).is_empty() {
        record["resourceTier"] = options["resourceTier"].clone();
    }
}

fn install_provider(
    tx: &mut Transaction,
    manifest: &mut Value,
    records: &mut Value,
    source: &Path,
    dest: &Path,
    layer: Layer,
    log: &mut dyn FnMut(Value),
) -> Result<()> {
    let selected = tx.resolve_source(source, dest)?;
    let rel = tx.relative(dest)?;
    if matches!(layer, Layer::Sr) {
        ownership::adopt_component(tx, manifest, records, &rel)?;
    }
    let version = ownership::version(tx, &selected);
    let current = ownership::version(tx, dest);
    let skip = match (layer, current.as_deref(), version.as_deref()) {
        (Layer::Mfg, Some(_), None) => nvidia(tx, dest, "fg"),
        (_, Some(current), Some(next)) => {
            let check = match layer {
                Layer::Mfg => nvidia(tx, dest, "fg"),
                Layer::Sr => selected == source,
            };
            check
                && compare_versions(current, next).is_gt()
                && !layer.can_lower(tx, manifest, records, &rel, next)?
        }
        _ => false,
    };
    if skip {
        log(
            json!({"code":"skipNewerVersion","params":{"rel":rel,"version":current,"ours":version}}),
        );
        return Ok(());
    }
    layer.install(
        tx,
        manifest,
        records,
        source,
        dest,
        &json!({"kind":"runtime","runtimeBitness":64,"newVersion":version}),
    )?;
    if matches!(layer, Layer::Mfg) {
        log(json!({"code":"mfgDlssgPrepared","params":{"rel":rel,"version":version}}));
    }
    Ok(())
}
