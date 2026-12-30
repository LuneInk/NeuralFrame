use super::*;
use crate::{
    hardware::adapters::has,
    storage::{self, wuwa},
};
use std::fs;
const STATUS: &str = "RTXMFG-Universal.status.json";
const NESTED: &str = r"MFG-Unlocker\RTXMFG-Universal.status.json";

fn candidates(dir: &Path, scan: &Value) -> Vec<(PathBuf, u64)> {
    let mut out = vec![];
    let protected = scan["chosen"]["path"]
        .as_str()
        .and_then(|s| wuwa::game_root(dir, Path::new(s)))
        .map(|p| p.join(wuwa::CLIENT));
    for row in std::iter::once(&scan["chosen"]).chain(items(&scan["exeCandidates"])) {
        let Some(name) = row["path"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let exe = Path::new(name);
        if !exe.is_absolute() {
            continue;
        }
        if let Some(client) = &protected {
            if key(client) != key(exe) {
                continue;
            }
        } else if has!(
            basename(exe),
            r"crash(?:report|handler|pad_handler)|(?:launcher|helper)(?:32|64)?\.exe$|^(?:unins|dlss5-feed-host)"
        ) {
            continue;
        }
        if !out.iter().any(|(p, _): &(PathBuf, u64)| p == exe) {
            out.push((exe.to_owned(), row["bitness"].as_u64().unwrap_or_default()));
        }
    }
    if out.is_empty()
        && let Some(client) = protected
    {
        out.push((client, 64));
    }
    out
}

fn mod_logs(dir: &Path) -> Vec<PathBuf> {
    let Ok(folder) = storage::checked_child(dir, "MFG-Unlocker") else {
        return vec![];
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return vec![];
    };
    let mut logs = vec![];
    for entry in entries.take(256).flatten() {
        let file = entry.path();
        if !has!(
            basename(&file),
            r"^RTXMFG-(?:[a-z0-9_-]+-[a-f0-9]{16}|Universal)\.log$"
        ) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() && !storage::is_redirect(&meta) {
            logs.push((meta.modified().ok(), file));
        }
    }
    logs.sort_by(|(a, l), (b, r)| b.cmp(a).then_with(|| l.cmp(r)));
    logs.into_iter().take(3).map(|(_, p)| p).collect()
}
fn temp_files(temp: &Path) -> Vec<PathBuf> {
    if !temp.is_absolute() {
        return vec![];
    }
    let Ok(entries) = fs::read_dir(temp) else {
        return vec![];
    };
    let mut out = vec![];
    for entry in entries
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("rtxmfg")
        })
        .take(60)
    {
        let Ok(info) = entry.metadata() else {
            continue;
        };
        if storage::is_redirect(&info) {
            continue;
        }
        if info.is_file() && is_status(&entry.path()) {
            out.push(entry.path());
        } else if info.is_dir()
            && let Ok(children) = fs::read_dir(entry.path())
        {
            out.extend(
                children
                    .take(60)
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| is_status(p)),
            );
        }
    }
    out
}
fn is_status(path: &Path) -> bool {
    basename(path).to_ascii_lowercase().ends_with("status.json")
}

fn sources(dir: &Path, exe: &Path, exes: &[(PathBuf, u64)], temp: &Path) -> Vec<PathBuf> {
    let bin = exe.parent().unwrap_or(dir);
    let mut folders = vec![bin.to_owned()];
    if exes.iter().all(|(p, _)| key(p) == key(exe)) && key(bin) != key(dir) {
        folders.push(dir.to_owned());
    }
    if exes
        .iter()
        .any(|(p, bits)| *bits == 32 && key(p) == key(exe))
        && let Ok(host) = storage::checked_child(bin, "host64")
    {
        folders.push(host);
    }
    let mut files = vec![];
    for folder in folders {
        for name in [
            "ReShade.log",
            "dlss5-feed.log",
            "dlss5-feed-host.log",
            "OptiScaler.log",
            "RTXMFG-Universal.log",
            STATUS,
            NESTED,
        ] {
            if let Ok(path) = storage::checked_child(&folder, name) {
                files.push(path);
            }
        }
        files.extend(mod_logs(&folder));
    }
    for name in [NESTED, STATUS] {
        if let Ok(file) = storage::checked_child(dir, name) {
            files.push(file);
        }
    }
    files.extend(temp_files(temp));
    let mut seen = HashSet::new();
    files.retain(|file| seen.insert(key(file)));
    files
}
fn fallback(proc: &Value, loaded: bool) -> Value {
    if !text(&proc["moduleError"]).is_empty() {
        state(
            "unreadable",
            "模块读取受限",
            "游戏进程存在，但系统不允许枚举模块；请使用相同权限运行管理器与游戏。",
        )
    } else if loaded {
        state(
            "loaded",
            "已加载，等待运行证据",
            "模块已进入游戏；当前插件尚未提供可确认成功执行的新遥测。进入实际场景后刷新；仅加载 DLL 不代表生效。",
        )
    } else {
        state(
            "not_loaded",
            "未发现运行模块",
            "系统模块表未发现对应运行库 / 插件。检查是否安装到实际游戏 EXE 目录；手动映射的插件需以日志为准。",
        )
    }
}
impl Detector {
    pub(super) fn probe(
        &mut self,
        dir: &Path,
        scan: &Value,
        temp: &Path,
        clock: impl Fn() -> u64,
        query: impl FnOnce(&[PathBuf]) -> Result<Value>,
    ) -> Value {
        let candidates = candidates(dir, scan);
        let executables = candidates
            .iter()
            .map(|(exe, _)| exe.clone())
            .collect::<Vec<_>>();
        if executables.is_empty() {
            return empty(
                clock(),
                "unreadable",
                "未定位游戏可执行文件",
                "请检查所选游戏目录或手动指定实际游戏 EXE；启动器不用于判断游戏运行状态。",
            );
        }
        let Ok(answer) = query(&executables) else {
            return empty(
                clock(),
                "unreadable",
                "进程检测失败",
                "进程查询超时或被系统拒绝；可稍后刷新。",
            );
        };
        let now = clock();
        if answer["unsupported"] == true {
            return empty(
                now,
                "unreadable",
                "系统暂不支持",
                "当前检测仅支持 Windows 游戏进程。",
            );
        }
        let found = items(&answer["processes"])
            .iter()
            .filter(|p| {
                executables
                    .iter()
                    .any(|exe| key(exe) == key(Path::new(text(&p["exe"]))))
            })
            .collect::<Vec<_>>();
        let unreadable = items(&answer["unreadable"]);
        let Some(&proc) = found.first() else {
            return if unreadable.is_empty() {
                empty(
                    now,
                    "stopped",
                    "游戏未运行",
                    "启动此游戏并进入实际场景，再点击检测。",
                )
            } else {
                empty(
                    now,
                    "unreadable",
                    "无法确认游戏进程",
                    "发现同名进程，但系统不允许读取路径；请让管理器与游戏使用相同权限后刷新。",
                )
            };
        };
        let root = key(dir);
        let exe = Path::new(text(&proc["exe"]));
        let unidentified = unreadable.iter().any(|p| {
            p["pid"] != proc["pid"]
                && text(&p["name"]).to_lowercase() == basename(exe).to_lowercase()
        });
        if found.len() > 1 || unidentified {
            self.ambiguous.insert(root, None);
            return if found.len() > 1 {
                empty(
                    now,
                    "ambiguous",
                    "检测到多个游戏进程",
                    "同一游戏有多个实例；关闭多余实例后刷新，避免混用不同进程的证据。",
                )
            } else {
                empty(
                    now,
                    "ambiguous",
                    "另有同名进程无法确认路径",
                    "有同名进程的路径不可读，共用的游戏日志无法区分实例；关闭多余实例或以相同权限重新检测。",
                )
            };
        }
        if self.ambiguous.get(&root) == Some(&None) {
            self.ambiguous.insert(root.clone(), Some(now));
        }
        let cutoff = self
            .ambiguous
            .get(&root)
            .copied()
            .flatten()
            .unwrap_or_default() as f64;
        if milliseconds(&proc["startedAt"]).is_some_and(|v| v > cutoff) {
            self.ambiguous.remove(&root);
        }
        self.running(proc, now, cutoff, sources(dir, exe, &candidates, temp))
    }
    fn running(&mut self, proc: &Value, now: u64, cutoff: f64, files: Vec<PathBuf>) -> Value {
        let session = format!(
            "{}:{}:{}",
            proc["pid"],
            if text(&proc["processBirth"]).is_empty() {
                text(&proc["startedAt"])
            } else {
                text(&proc["processBirth"])
            },
            key(Path::new(text(&proc["exe"])))
        );
        let mut events = vec![];
        let mut warnings = vec![];
        let mut statuses = vec![];
        let mut proxies = vec![];
        for file in files {
            let Some(tail) = Tail::read(&file) else {
                continue;
            };
            let hk = format!("{session}|{}", key(&file));
            let log = &tail.log;
            if is_status(&file) {
                let mut proxy = None;
                if let Some(raw) = evidence::status(log, proc, now as f64) {
                    statuses.push(evidence::mfg(&raw, log, proc, now as f64));
                    proxy = evidence::standalone(
                        &raw,
                        log,
                        now as f64,
                        self.standalone.get(&hk).unwrap_or(&Value::Null),
                    );
                } else {
                    warnings.push(format!(
                        "{}：旧状态、不同进程或缺少有效会话信息，已忽略。",
                        basename(&file)
                    ));
                }
                if let Some(value) = proxy {
                    self.standalone.insert(hk, value["history"].clone());
                    proxies.push(value);
                } else {
                    self.standalone.remove(&hk);
                }
                continue;
            }
            let sample = History::observe(&tail, proc, now as f64, self.history.get(&hk));
            events.extend(sample.events.iter().filter(|e| time(e) > cutoff).cloned());
            self.history.insert(hk, sample);
            if log["mtime"]
                .as_f64()
                .zip(milliseconds(&proc["startedAt"]))
                .is_some_and(|(t, s)| t < s)
            {
                warnings.push(format!("{}：早于本次启动，已忽略。", basename(&file)));
            }
        }
        let parsed = events::parse(&events, now as f64);
        if parsed["mfg"].is_object() {
            statuses.push(parsed["mfg"].clone());
        }
        let incomplete = |v: &Value| matches!(text(&v["state"]), "waiting" | "stale");
        statuses.sort_by(|a, b| {
            incomplete(a)
                .cmp(&incomplete(b))
                .then_with(|| time(b).total_cmp(&time(a)))
        });
        proxies.sort_by(|a, b| time(&b["standalone"]).total_cmp(&time(&a["standalone"])));
        let modules = items(&proc["modules"]);
        let mfg = statuses.into_iter().next().unwrap_or_else(|| {
            fallback(
                proc,
                modules
                    .iter()
                    .any(|m| has!(text(&m["name"]), r"nvngx_dlssg|renodx-mfg|MFGUnlock")),
            )
        });
        let nr = proxies
            .first()
            .map(|v| v["nr"].clone())
            .or_else(|| parsed["nr"].is_object().then(|| parsed["nr"].clone()))
            .unwrap_or_else(|| {
                fallback(
                    proc,
                    modules
                        .iter()
                        .any(|m| has!(text(&m["name"]), r"nvngx_dlssnr|renodx-dlss|dlss5-feed")),
                )
            });
        let mut unique = HashSet::new();
        warnings.retain(|s| unique.insert(s.clone()));
        warnings.truncate(8);
        let mut result = json!({"ok":true,"checkedAt":now,"processState":"running","process":proc,"modules":modules,"nr":nr,"mfg":mfg,
            "overlays":overlays::loaded(proc,now),"warnings":warnings,"evidence":parsed["evidence"],
            "requestedMultiplier":if mfg["requestedMultiplier"].is_number(){&mfg["requestedMultiplier"]}else{&parsed["requested"]}});
        if let Some(proxy) = proxies.first() {
            result["standalone"] = proxy["standalone"].clone();
        }
        result
    }
}
