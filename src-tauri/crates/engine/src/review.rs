//! A review owns a game-specific record. The first pass is read-only and the
//! second pass takes new fingerprints, including files shared by several games.
pub mod batch;
mod confirm;
mod impact;
mod inventory;
mod locks;
pub mod managed;
mod plan;
pub mod selection;
#[cfg(test)]
mod tests;
use crate::{
    components::{digest_id, hash, now, path_key, read_json, safe, write_json},
    library::{foreign, inspection, version::Version},
    pe::Pe,
    runtime,
    storage::{
        self,
        deployment::{self, binary},
        journal::JournalError,
        transaction::{self, Transaction},
        wuwa,
    },
};
use anyhow::{Context, Result, ensure};
pub use confirm::{Hooks, Sessions};
use confirm::{Work, transaction_for};
pub use impact::{category, impact};
pub use inventory::{candidate_files, feature_mismatch, native_targets, route_hashes};
pub use plan::{deployment_kind, occupied, reservation};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

/// Carry structured failures such as prerequisite details across nested
/// transactions without dropping the fields the renderer needs to recover.
#[derive(Debug)]
pub struct Failure(pub Value);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            self.0["message"]
                .as_str()
                .unwrap_or_else(|| text(&self.0["code"])),
        )
    }
}
impl std::error::Error for Failure {}
pub fn rejected(code: &str, message: impl Into<String>) -> anyhow::Error {
    Failure(json!({"ok":false,"code":code,"message":message.into()})).into()
}
pub fn response(err: &anyhow::Error) -> Value {
    if let Some(failure) = err.downcast_ref::<Failure>() {
        return failure.0.clone();
    }
    if let Some(missing) = err.downcast_ref::<runtime::Missing>() {
        return missing.response();
    }
    let mut result = json!({"ok":false,"message":err.to_string()});
    if let Some(e) = err.downcast_ref::<JournalError>() {
        result["code"] = json!(e.code());
    }
    result
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn entries(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}
fn key(rel: &str) -> String {
    rel.replace('/', "\\").to_lowercase()
}
fn name(file: &Path) -> &str {
    file.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
}
fn path(value: &Value) -> &Path {
    Path::new(text(value))
}
fn map_entries(v: &Value) -> HashMap<String, &Value> {
    entries(v).map(|(k, v)| (key(k), v)).collect()
}
fn shared_name(root: &Path, file: &Path) -> bool {
    file.is_absolute()
        && file.parent().is_some_and(|p| path_key(p) == path_key(root))
        && matches!(
            name(file).to_ascii_lowercase().as_str(),
            "reshade32.dll" | "reshade64.dll"
        )
}
fn check_game(dir: &Path) -> Result<()> {
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(rejected("errUnsafeTarget", "无效的游戏目录"));
    }
    storage::verify_parents(dir).map_err(|_| rejected("errUnsafeTarget", "无效的游戏目录"))?;
    Ok(())
}
pub fn disk_info(file: &Path) -> Result<Value> {
    match file.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_file() || storage::is_redirect(&meta) => {
            return Err(rejected(
                "errUnsafeTarget",
                format!("目标不是普通文件：{}", file.display()),
            ));
        }
        _ => (),
    }
    let parent = file.parent().context("无效的组件路径")?;
    deployment::inspect(parent, name(file)).map_err(|e| match e.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::NotFound => rejected(
            "errPreviewChanged",
            format!("校验期间文件已变化，请重新检查：{}", file.display()),
        ),
        _ => e.into(),
    })
}
#[derive(Default)]
struct Pass(HashMap<String, Value>);
impl Pass {
    fn inspect(&mut self, file: &Path) -> Result<Value> {
        let id = path_key(file);
        if let Some(v) = self.0.get(&id) {
            return Ok(v.clone());
        }
        let info = disk_info(file)?;
        self.0.insert(id, info.clone());
        Ok(info)
    }
}

#[derive(Clone)]
pub struct Review {
    pub profile: PathBuf,
    pub root: PathBuf,
    pub shared: PathBuf,
}
impl Review {
    pub fn new(profile: &Path) -> Self {
        Self {
            profile: profile.into(),
            root: profile.join("component-management-v1"),
            shared: crate::library::moves::vulkan_directory(profile),
        }
    }
    pub fn file(&self, dir: &Path) -> Result<PathBuf> {
        safe(&self.root, &format!("{}.json", hash(path_key(dir))))
    }
    pub fn read(&self, dir: &Path) -> Result<Value> {
        let corrupt = || {
            rejected(
                "errComponentRecord",
                "组件记录损坏，请先修复记录；不会自动解除版本锁定。",
            )
        };
        let data = read_json(
            &self.file(dir)?,
            json!({"version":1,"dir":std::path::absolute(dir)?,"lock":null,"receipts":{}}),
        )
        .map_err(|_| corrupt())?;
        if data["version"] != 1
            || !path(&data["dir"]).is_absolute()
            || path_key(path(&data["dir"])) != path_key(dir)
            || !data["receipts"].is_object()
            || (!data["lock"].is_null()
                && (!data["lock"]["files"].is_object()
                    || data["lock"]
                        .get("sharedFiles")
                        .is_some_and(|s| !s.is_object())))
        {
            return Err(corrupt());
        }
        for (file, _) in entries(&data["lock"]["sharedFiles"]) {
            if !shared_name(&self.shared, Path::new(file)) {
                return Err(rejected("errComponentRecord", "共享组件锁定路径无效"));
            }
        }
        Ok(data)
    }
    pub fn save(&self, dir: &Path, record: &Value) -> Result<()> {
        write_json(&self.file(dir)?, record)
    }
    pub fn evidence(applied: &Value) -> Value {
        if applied.is_null() {
            return Value::Null;
        }
        let mut out =
            json!({"at":applied["at"],"restartRequired":applied["restartRequired"]==true});
        let request = &applied["request"];
        if let Some(path) = request["config"]["exePath"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| request["exePath"].as_str())
        {
            out["exePath"] = json!(path);
        }
        out
    }
    pub fn last_application(&self, dir: &Path) -> Result<Value> {
        Ok(Self::evidence(&self.read(dir)?["lastApplied"]))
    }
}
