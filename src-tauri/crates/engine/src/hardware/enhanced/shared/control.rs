//! Preserve user changes when an MFG release moves its control and UI files
//! between the executable directory and MFG-Unlocker. Planning is read only.
use super::{Transaction, components, ini, items, original_path, replaced, same, string};
use crate::hardware::enhanced::control::{self, CONTROL, MOD_CONTROL, MOD_UI, UI};
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) enum Plan {
    Normal,
    Keep,
    Edit {
        file: PathBuf,
        expected: String,
        bytes: Vec<u8>,
    },
    Move {
        file: PathBuf,
        expected: String,
        dest: PathBuf,
        bytes: Vec<u8>,
    },
}

impl Plan {
    fn keep(keep: bool) -> Self {
        if keep { Self::Keep } else { Self::Normal }
    }
}

fn slot(tx: &Transaction, manifest: &Value, name: &str) -> Result<PathBuf> {
    let exe = tx.safe(string(&manifest["game"]["exe"]))?;
    let path = exe.with_file_name(name.replace('/', "\\"));
    Ok(tx.safe(&tx.relative(&path)?)?)
}

fn ui_plan(tx: &Transaction, manifest: &Value, rel: &str) -> Result<Option<Plan>> {
    let ui = &manifest["graphicsRoute"]["uiControl"];
    if !ui.is_object() {
        return Ok(None);
    }
    let active = string(&ui["rel"]);
    let origin = ui["originRel"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| string(&ui["migratedFrom"]));
    for name in [origin, active] {
        ensure!(
            matches!(name, "" | UI | MOD_UI),
            "无法确认 MFG 界面配置位置，已停止还原。"
        );
    }
    let source = (!active.is_empty())
        .then(|| slot(tx, manifest, active))
        .transpose()?;
    let dest = (!origin.is_empty())
        .then(|| slot(tx, manifest, origin))
        .transpose()?;
    let rel_for = |path: &PathBuf| tx.relative(path);
    let from = source.as_ref().map(rel_for).transpose()?;
    let to = dest.as_ref().map(rel_for).transpose()?;
    let is_origin = to.as_ref().is_some_and(|s| same(s, rel));
    let is_active = from.as_ref().is_some_and(|s| same(s, rel));
    if !is_origin && !is_active {
        return Ok(None);
    }
    if ui["origin"] == "none" {
        return Ok(Some(Plan::Keep));
    }
    let mut edited = ui["edited"] == true;
    let payload = if let Some(path) = source.as_ref().filter(|path| tx.exists(path)) {
        ensure!(tx.is_file(path), "UI 配置文件不是普通文件。");
        ensure!(
            tx.effective(path)
                .is_none_or(|p| p.metadata().is_ok_and(|s| s.len() <= 65536)),
            "UI 配置文件超出 64 KiB 限制。"
        );
        let bytes = tx.read(path)?;
        ensure!(bytes.len() <= 65536, "UI 配置文件超出 64 KiB 限制。");
        ensure!(
            !bytes.starts_with(&[0xff, 0xfe]) || bytes.len().is_multiple_of(2),
            "UI 配置文件的 UTF-16 数据不完整。"
        );
        ensure!(
            !ini::decode(&bytes).contains('\0'),
            "UI 配置文件包含无效的空字节。"
        );
        let sha = components::hash(&bytes);
        edited |= [&ui["installed"], &ui["originSha"]]
            .iter()
            .any(|v| !string(v).is_empty() && string(v) != sha);
        Some((path.clone(), sha, bytes))
    } else {
        None
    };
    if is_active && is_origin {
        return Ok(Some(Plan::keep(edited)));
    }
    if is_origin {
        let dest = dest.expect("origin path");
        if tx.exists(&dest) {
            ensure!(
                !edited,
                "无法安全还原界面设置：同时存在新建的 {origin} 与已修改的 {active}，请先手动合并后再还原。"
            );
            return Ok(Some(Plan::Keep));
        }
        if edited && let Some((file, expected, bytes)) = payload {
            return Ok(Some(Plan::Move {
                file,
                expected,
                dest,
                bytes,
            }));
        }
        return Ok(Some(Plan::Normal));
    }
    let prior = to
        .as_deref()
        .is_some_and(|name| replaced(manifest, name).is_some());
    Ok(Some(Plan::keep(edited && !prior)))
}

fn restore_fields(current: &Value, saved: &Value) -> Option<Value> {
    let mut data = current.clone();
    for (name, field) in saved["fields"].as_object().into_iter().flatten() {
        if data.get(name) != field.get("value") {
            continue;
        }
        if let Some(before) = field.get("before") {
            data[name] = before.clone();
        } else if let Some(map) = data.as_object_mut() {
            map.shift_remove(name);
        }
    }
    if saved["created"] == true {
        if data.as_object().is_some_and(|map| map.is_empty()) {
            return None;
        }
        if data.get("followGame").is_none() {
            data["followGame"] = current.get("followGame").cloned().unwrap_or(true.into());
        }
        if data.get("multiplier").is_none() {
            data["multiplier"] = current.get("multiplier").cloned().unwrap_or(1.into());
        }
    }
    Some(data)
}

fn read_current(tx: &Transaction, path: &Path, name: &str) -> Result<(Value, String, Vec<u8>)> {
    ensure!(
        tx.is_file(path)
            && tx
                .effective(path)
                .is_none_or(|p| p.metadata().is_ok_and(|s| s.len() <= 4096)),
        "{name} 超出上游配置格式或 4096 字节限制。"
    );
    let bytes = tx.read(path)?;
    let data = control::parse(&bytes, name)?;
    Ok((data, components::hash(&bytes), bytes))
}

fn control_plan(tx: &Transaction, manifest: &Value, rel: &str) -> Result<Option<Plan>> {
    let route = &manifest["graphicsRoute"];
    let saved = &route["control"];
    if !saved.is_object() {
        return Ok(None);
    }
    let active = route["controlRel"]
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or(CONTROL);
    ensure!(
        matches!(active, CONTROL | MOD_CONTROL),
        "无法确认当前 MFG 配置位置，已停止还原。"
    );
    let other = if active == MOD_CONTROL {
        CONTROL
    } else {
        MOD_CONTROL
    };
    let file = slot(tx, manifest, active)?;
    let dest = slot(tx, manifest, other)?;
    let source_rel = tx.relative(&file)?;
    let dest_rel = tx.relative(&dest)?;
    let origin = if let Some(name) = saved.get("originRel") {
        ensure!(
            name.is_null() || matches!(name.as_str(), Some(CONTROL | MOD_CONTROL)),
            "无法确认原始 MFG 配置位置，已停止还原并保留现有文件。"
        );
        name.as_str()
    } else if saved["created"] == true {
        None
    } else if replaced(manifest, &source_rel).is_some() {
        Some(active)
    } else if replaced(manifest, &dest_rel).is_some() {
        Some(other)
    } else {
        None
    };
    let is_active = same(&source_rel, rel);
    let is_origin = origin == Some(other) && same(&dest_rel, rel);
    if !is_active && !is_origin {
        return Ok(None);
    }
    if origin != Some(other) {
        if !tx.exists(&file) {
            return Ok(Some(Plan::keep(origin.is_none() || tx.exists(&dest))));
        }
        let Ok((current, expected, _)) = read_current(tx, &file, active) else {
            ensure!(
                !tx.exists(&dest),
                "无法安全还原配置：同时存在外部新建的 {other} 与格式异常的 {active}，请先手动合并后再还原。"
            );
            return Ok(Some(Plan::Keep));
        };
        if saved["edited"] != true && saved["installed"] == expected {
            return Ok(Some(Plan::Normal));
        }
        ensure!(
            !tx.exists(&dest),
            "无法安全还原配置：同时存在已修改的 {active} 与外部新建的 {other}，请先手动合并后再还原。"
        );
        let Some(data) = restore_fields(&current, saved) else {
            return Ok(Some(Plan::Normal));
        };
        if data == current {
            return Ok(Some(Plan::Keep));
        }
        let Ok(bytes) = control::serialize(&data, CONTROL) else {
            return Ok(Some(Plan::Keep));
        };
        return Ok(Some(Plan::Edit {
            file,
            expected,
            bytes,
        }));
    }
    let prior = replaced(manifest, &dest_rel);
    if is_origin {
        if !tx.exists(&file) {
            return Ok(Some(Plan::keep(tx.exists(&dest))));
        }
        let current = read_current(tx, &file, active).and_then(|row| {
            control::validate(&row.0, true, active)?;
            Ok(row)
        });
        let edited = current
            .as_ref()
            .is_ok_and(|(_, sha, _)| saved["edited"] == true || saved["installed"] != *sha);
        if tx.exists(&dest) {
            ensure!(
                current.is_ok() && !edited,
                "无法安全还原配置：同时存在外部新建的 {other} 与已修改的 {active}，请先手动合并后再还原。"
            );
            return Ok(Some(Plan::Keep));
        }
        let Ok((current, expected, raw)) = current else {
            bail!(
                "当前配置文件格式无效或不可信，无法安全迁移还原到 {other}；已保留现有文件：{active}"
            );
        };
        if !edited {
            return Ok(Some(Plan::Normal));
        }
        let Some(prior) = prior else {
            bail!("原始配置备份记录缺失，无法安全还原：{other}");
        };
        let backup = original_path(tx.root(), manifest, string(&prior["rel"]))?;
        ensure!(
            tx.is_file(&backup),
            "原始配置备份缺失或异常，无法安全还原：{other}"
        );
        let Ok((_, digest, _)) = read_current(tx, &backup, other) else {
            bail!("原始配置备份格式异常，无法安全还原：{other}");
        };
        ensure!(
            prior.get("originalSha256").is_none_or(|v| v == &digest),
            "原始配置备份指纹不匹配，无法安全还原：{other}"
        );
        let data = restore_fields(&current, saved).unwrap_or_else(|| current.clone());
        let bytes = if data == current {
            raw
        } else {
            control::serialize(&data, other)?
        };
        return Ok(Some(Plan::Move {
            file,
            expected,
            dest,
            bytes,
        }));
    }
    if !tx.exists(&file) {
        return Ok(Some(Plan::Keep));
    }
    if prior.is_some() {
        return Ok(Some(Plan::Normal));
    }
    let Ok((_, expected, _)) = read_current(tx, &file, active) else {
        return Ok(Some(Plan::Keep));
    };
    ensure!(
        saved["edited"] != true && saved["installed"] == expected,
        "原始配置备份记录缺失，无法安全还原已修改的 {active}。"
    );
    Ok(Some(Plan::Normal))
}

pub(super) fn plan(tx: &Transaction, manifest: &Value, rel: &str) -> Result<Plan> {
    if !matches!(string(&manifest["route"]), "xemfg" | "mfg-scene-feed") {
        return Ok(Plan::Normal);
    }
    let graphics = &manifest["graphicsRoute"];
    if items(&graphics["preservedUiConfigs"])
        .iter()
        .any(|r| same(string(r), rel))
        && tx.exists(&tx.safe(rel)?)
    {
        return Ok(Plan::Keep);
    }
    if let Some(result) = ui_plan(tx, manifest, rel)? {
        return Ok(result);
    }
    if let Some(result) = control_plan(tx, manifest, rel)? {
        return Ok(result);
    }
    let active = graphics["controlRel"].as_str().unwrap_or(CONTROL);
    for name in items(&graphics["migratedFrom"]).iter().map(string) {
        if name != active && matches!(name, CONTROL | MOD_CONTROL) {
            let old = slot(tx, manifest, name)?;
            if tx.relative(&old)? == rel {
                return Ok(Plan::keep(tx.exists(&old)));
            }
        }
    }
    Ok(Plan::Normal)
}
