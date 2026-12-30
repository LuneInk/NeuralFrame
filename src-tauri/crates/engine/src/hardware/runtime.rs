//! Session-scoped runtime detection. Process identity, module load, requested
//! settings and measured provider output remain separate pieces of evidence.
mod events;
mod evidence;
mod overlays;
mod probe;
mod process;
mod tail;
#[cfg(test)]
mod tests;
use anyhow::{Result, bail, ensure};
pub use overlays::check as background_overlays;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};
use tail::{History, Tail, milliseconds};
const FRESH: f64 = 30_000.0;
const MAX_LOG: u64 = 256 * 1024;
use crate::windows_path::key;
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn basename(path: &Path) -> &str {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}
fn time(v: &Value) -> f64 {
    v["at"].as_f64().unwrap_or_default()
}
fn state_with(code: &str, label: &str, detail: &str, mut extra: Value) -> Value {
    extra["state"] = code.into();
    extra["label"] = label.into();
    extra["detail"] = detail.into();
    extra
}
fn state(code: &str, label: &str, detail: &str) -> Value {
    state_with(code, label, detail, json!({}))
}
fn empty(now: u64, code: &str, label: &str, detail: &str) -> Value {
    let message = state(code, label, detail);
    json!({"ok":true,"checkedAt":now,"processState":code,"process":null,"modules":[],"nr":message,"mfg":message,"warnings":[],"evidence":[]})
}
pub fn module_state(runtime: &Value, file: &Path) -> Value {
    let ext = file
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "dll" | "addon" | "addon32" | "addon64" | "asi" | "exe"
    ) {
        return state("resource", "配置 / 资源", "此类文件不作为进程模块加载。");
    }
    let modules = items(&runtime["modules"]);
    let path = key(file);
    if modules
        .iter()
        .any(|m| key(Path::new(text(&m["path"]))) == path)
    {
        return state("loaded", "已加载", "在当前游戏进程的模块表中找到同一路径。");
    }
    if modules
        .iter()
        .any(|m| text(&m["name"]).to_lowercase() == basename(file).to_lowercase())
    {
        return state(
            "other_path",
            "从其他路径加载",
            "当前进程使用了同名文件的另一份副本；展开运行时证据查看路径。",
        );
    }
    if runtime["processState"] == "stopped" {
        return state("stopped", "游戏未运行", "没有匹配到游戏进程。");
    }
    if runtime["processState"] != "running" || !text(&runtime["process"]["moduleError"]).is_empty()
    {
        return state(
            "unreadable",
            "无法读取模块",
            "进程权限受限、无法匹配或模块枚举失败。",
        );
    }
    state(
        "not_loaded",
        "模块表未发现",
        "当前模块表未发现此文件；手动映射模块可能不在系统模块表中。",
    )
}

/// FIFO, with updates preserving insertion order, as in the old Map caches.
struct Cache<T, const LIMIT: usize>(VecDeque<(String, T)>);
impl<T, const LIMIT: usize> Default for Cache<T, LIMIT> {
    fn default() -> Self {
        Self(VecDeque::new())
    }
}
impl<T, const LIMIT: usize> Cache<T, LIMIT> {
    fn get(&self, k: &str) -> Option<&T> {
        self.0.iter().find(|(s, _)| s == k).map(|(_, v)| v)
    }
    fn remove(&mut self, k: &str) {
        self.0.retain(|(s, _)| s != k);
    }
    fn insert(&mut self, k: String, v: T) {
        if let Some((_, current)) = self.0.iter_mut().find(|(s, _)| s == &k) {
            *current = v;
            return;
        }
        if self.0.len() == LIMIT {
            self.0.pop_front();
        }
        self.0.push_back((k, v));
    }
}
#[derive(Default)]
struct Detector {
    scans: Cache<(u64, Value), 32>,
    results: Cache<Value, 32>,
    history: Cache<History, 150>,
    standalone: Cache<Value, 64>,
    ambiguous: Cache<Option<u64>, 32>,
}
impl Detector {
    fn inspect(&mut self, dir: &Path) -> Result<Value> {
        ensure!(dir.is_absolute(), "无效的游戏目录");
        let k = key(dir);
        let now = super::now();
        if let Some(result) = self.results.get(&k)
            && result["checkedAt"]
                .as_u64()
                .and_then(|t| now.checked_sub(t))
                .is_some_and(|age| age < 2500)
        {
            return Ok(result.clone());
        }
        let scan = if let Some((at, scan)) = self.scans.get(&k)
            && now.checked_sub(*at).is_some_and(|age| age <= 30_000)
        {
            scan.clone()
        } else {
            let scan = crate::library::inspection::scan_game(dir, None);
            self.scans.insert(k.clone(), (super::now(), scan.clone()));
            scan
        };
        let result = self.probe(
            dir,
            &scan,
            &std::env::temp_dir(),
            super::now,
            process::query,
        );
        self.results.insert(k, result.clone());
        Ok(result)
    }
}
pub fn inspect(dir: &Path) -> Result<Value> {
    static DETECTOR: LazyLock<Mutex<Detector>> = LazyLock::new(Mutex::default);
    DETECTOR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .inspect(dir)
}

/// Deterministic read-only adapters for the native parity tests. Injected
/// process answers use their own detector and cannot alter desktop history.
pub fn evaluate(operation: &str, data: &Value) -> Result<Value> {
    let now = data["now"].as_f64().unwrap_or_default();
    let log = &data["log"];
    let proc = &data["process"];
    let prev = &data["previous"];
    Ok(match operation {
        "parseEvents" => events::parse(items(&data["events"]), now),
        "parseMfgStatus" => evidence::status(log, proc, now)
            .map(|s| evidence::mfg(&s, log, proc, now))
            .unwrap_or_default(),
        "parseStandalone" => {
            evidence::standalone(&data["status"], log, now, prev).unwrap_or_default()
        }
        "logEvents" => Value::Array(Tail::from_value(log).events(
            proc,
            now,
            prev["baseline"].as_u64().zip(prev["size"].as_u64()),
        )),
        "moduleState" => module_state(&data["runtime"], Path::new(text(&data["file"]))),
        "loadedOverlays" => overlays::loaded(proc, now as u64),
        "probe" => {
            let dir = Path::new(text(&data["gameDir"]));
            ensure!(dir.is_absolute(), "无效的游戏目录");
            let temp = Path::new(text(&data["temp"]));
            let mut detector = Detector::default();
            Value::Array(
                items(&data["samples"])
                    .iter()
                    .map(|sample| {
                        detector.probe(
                            dir,
                            &data["scan"],
                            temp,
                            || sample["now"].as_u64().unwrap_or_default(),
                            |_| Ok(sample["answer"].clone()),
                        )
                    })
                    .collect(),
            )
        }
        _ => bail!("未知的运行诊断操作"),
    })
}
