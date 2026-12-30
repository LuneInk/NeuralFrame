//! Read-only foreign deployment receipts and ReShade early-loading diagnostics.
use super::{basename, key, read_metadata, resolve, version::Version};
use crate::windows_path::relative_child as relative;
use crate::{
    components,
    hardware::enhanced::{ini, logs},
    storage,
};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::UNIX_EPOCH,
};

const MAX_JSON: u64 = 512 * 1024;
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn items(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn first<'a>(v: &'a Value, keys: &[&str]) -> &'a Value {
    keys.iter()
        .find_map(|k| v.get(*k).filter(|v| !v.is_null()))
        .unwrap_or(&Value::Null)
}
fn unique<T: PartialEq>(items: &mut Vec<T>, value: T) {
    if !items.contains(&value) {
        items.push(value);
    }
}
fn read(path: &Path, max: u64) -> Option<Value> {
    let stat = path.symlink_metadata().ok()?;
    if !stat.is_file() || storage::is_redirect(&stat) || stat.len() == 0 || stat.len() > max {
        return None;
    }
    serde_json::from_slice(&read_metadata(path, max)?).ok()
}

pub fn proxy_product(file: &Path) -> Option<&'static str> {
    let name = Version::open(file).product()?;
    [
        "Ultimate ASI Loader",
        "Special K",
        "REFramework",
        "Script Hook V",
        "Cyber Engine Tweaks",
        "RED4ext",
        "ReShade",
        "OptiScaler",
        "RTX Encore",
        "DXVK",
        "dgVoodoo",
    ]
    .into_iter()
    .find(|v| v.eq_ignore_ascii_case(&name))
}
pub fn local_app_data() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(r"AppData\Local"))
        })
}

pub fn recorded_root(root: &Path, exe: &Path) -> Option<PathBuf> {
    if exe.to_string_lossy().trim().is_empty() {
        return None;
    }
    let exe = resolve(exe);
    if relative(root, &exe).is_some() {
        return Some(resolve(root));
    }
    for parent in exe.ancestors().skip(1) {
        if basename(parent).to_lowercase() == basename(root).to_lowercase() {
            let rel = relative(parent, &exe)?;
            return (!rel.as_os_str().is_empty() && root.join(rel).exists())
                .then(|| parent.to_owned());
        }
    }
    None
}

fn child(root: &Path, path: &Path) -> Option<PathBuf> {
    let rel = relative(root, path)?;
    storage::checked_child(root, rel.to_str()?).ok()
}

fn master(root: &Path) -> Option<Value> {
    let file = storage::checked_child(root, r"_DLSS5Master_Backup\manifest.json").ok()?;
    let data = read(&file, MAX_JSON).filter(Value::is_object)?;
    let name = |fields: &[&str]| {
        first(&data, fields)
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let route = name(&["Route", "route"]);
    let exe = name(&["Exe", "exe"]);
    let date = first(&data, &["Date", "date"]).as_str();
    let count = items(first(&data, &["Replaced", "replaced"])).len()
        + items(first(&data, &["Added", "added"])).len();
    let label = route.map(|v| format!("路线：{v}，")).unwrap_or_default();
    Some(
        json!({"id":"dlss5-master","tool":"DLSS 5 Master","route":route,"exe":exe,"date":date,"filesCount":count,
        "summary":format!("检测到 DLSS 5 Master 安装记录（{label}涉及 {count} 个文件）。")}),
    )
}

fn manager(root: &Path, local: &Path, results: &mut Vec<Value>) {
    let Ok(files) = fs::read_dir(local.join(r"DLSS5Manager\Installs")) else {
        return;
    };
    let mut files = files
        .flatten()
        .filter(|f| {
            f.file_type().is_ok_and(|t| t.is_file())
                && f.file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".json")
        })
        .collect::<Vec<_>>();
    files.sort_by_key(|f| f.file_name());
    for file in files.into_iter().take(128) {
        let Some(data) = read(&file.path(), 256 * 1024) else {
            continue;
        };
        let exe = Path::new(text(&data["ExecutablePath"]));
        let Some(old_root) = recorded_root(root, exe) else {
            continue;
        };
        let targets = items(&data["Files"]);
        let count = targets
            .iter()
            .filter_map(|row| relative(&old_root, Path::new(row["TargetPath"].as_str()?)))
            .filter_map(|rel| storage::checked_child(root, rel.to_str()?).ok())
            .filter(|p| p.exists())
            .count();
        if !targets.is_empty() && count == 0 {
            continue;
        }
        let name = relative(&old_root, exe).filter(|p| !p.as_os_str().is_empty());
        results.push(json!({"id":"dlss5-manager","tool":"DLSS5Manager","route":null,"exe":name,
            "date":data["InstalledAtUtc"].as_str(),"filesCount":count,
            "summary":format!("检测到 DLSS5Manager 安装记录（当前目录存在 {count} 个关联文件）。")}));
    }
}

fn record(
    root: &Path,
    records: &mut Vec<Value>,
    dir: &Path,
    name: &str,
    source: &str,
    sha: &str,
) -> bool {
    static DLL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)^[^\\/:*?"<>|\x00-\x1f]{1,240}\.dll$"#).unwrap());
    if !dir.is_absolute() || !DLL.is_match(name) || !DLL.is_match(source) {
        return false;
    }
    let Some(file) = child(root, &dir.join(name)) else {
        return false;
    };
    let normalized = key(&file);
    let prior = records
        .iter()
        .position(|row| key(Path::new(text(&row["file"]))) == normalized);
    let digest = sha.to_ascii_lowercase();
    let digest = if components::digest_id(&digest) {
        digest.into()
    } else if let Some(old) = prior
        .map(|i| &records[i])
        .filter(|row| text(&row["source"]).to_lowercase() == source.to_lowercase())
    {
        old["sha256"].clone()
    } else {
        Value::Null
    };
    let row = json!({"file":file,"source":source,"sha256":digest});
    if let Some(index) = prior {
        records[index] = row;
    } else {
        records.push(row);
    }
    true
}

pub fn rhi_custom_dlls(root: &Path, folders: &[PathBuf], local: Option<&Path>) -> Vec<Value> {
    let mut dirs = vec![root.to_owned()];
    for dir in folders {
        unique(&mut dirs, dir.clone());
    }
    let mut records = Vec::new();
    if let Some(data) =
        local.and_then(|base| read(&base.join(r"RHI\custom_dll_installs.json"), 4 * 1024 * 1024))
    {
        for (_, group) in data.as_object().into_iter().flatten() {
            for row in items(group) {
                let dir = Path::new(text(&row["InstallPath"]));
                if record(
                    root,
                    &mut records,
                    dir,
                    text(&row["InstalledAs"]),
                    text(&row["Source"]),
                    text(&row["Sha256"]),
                ) {
                    unique(&mut dirs, dir.to_owned());
                }
            }
        }
    }
    for dir in dirs {
        let Some(data) = child(root, &dir.join("rhi_install.txt")).and_then(|p| read(&p, MAX_JSON))
        else {
            continue;
        };
        for (component, entry) in data["components"].as_object().into_iter().flatten() {
            if !component.to_ascii_lowercase().starts_with("customdll:") {
                continue;
            }
            for name in items(&entry["files"]) {
                record(
                    root,
                    &mut records,
                    &dir,
                    text(name),
                    &component["customdll:".len()..],
                    "",
                );
            }
        }
    }
    records
}

fn rhi(root: &Path, local: Option<&Path>, exe: Option<&Path>) -> Option<Value> {
    let mut labels = Vec::new();
    if let Some(local) = local {
        for name in ["installed.json", "aux_installed.json"] {
            let Some(data) = read(&local.join("RHI").join(name), MAX_JSON) else {
                continue;
            };
            let rows: Vec<_> = if data.is_array() {
                items(&data).iter().collect()
            } else if data["Records"].is_array() {
                items(&data["Records"]).iter().collect()
            } else {
                data.as_object()
                    .into_iter()
                    .flatten()
                    .map(|(_, v)| v)
                    .collect()
            };
            for row in rows {
                let dir = text(first(
                    row,
                    &["InstallPath", "installPath", "GamePath", "gamePath"],
                ));
                if dir.trim().is_empty() || relative(root, Path::new(dir)).is_none() {
                    continue;
                }
                let file = first(
                    row,
                    &[
                        "InstalledFileName",
                        "installedFileName",
                        "AddonFileName",
                        "FileName",
                    ],
                );
                if let Some(file) = file.as_str().filter(|v| !v.trim().is_empty())
                    && !Path::new(dir).join(basename(Path::new(file))).exists()
                {
                    continue;
                }
                let label = first(row, &["AuxType", "ModName", "Component"])
                    .as_str()
                    .or_else(|| file.as_str())
                    .unwrap_or("Mod")
                    .trim();
                if !label.is_empty() {
                    unique(&mut labels, label.to_owned());
                }
            }
        }
    }
    let dirs = exe
        .and_then(Path::parent)
        .map(Path::to_owned)
        .into_iter()
        .collect::<Vec<_>>();
    for row in rhi_custom_dlls(root, &dirs, local) {
        if let Some(rel) = relative(root, Path::new(text(&row["file"]))) {
            unique(
                &mut labels,
                format!("{} → {}", text(&row["source"]), rel.display()),
            );
        }
    }
    if labels.is_empty() {
        return None;
    }
    let list = labels[..labels.len().min(4)].join(" / ");
    Some(
        json!({"id":"rhi","tool":"RHI","route":list,"exe":null,"date":null,"filesCount":labels.len(),
        "summary":format!("检测到 RHI 部署记录（{list}）。")}),
    )
}

pub fn inspect(root: &Path, scan: &Value, has_own_manifest: bool) -> Value {
    inspect_at(root, scan, has_own_manifest, local_app_data().as_deref())
}

pub fn inspect_at(root: &Path, scan: &Value, own: bool, local: Option<&Path>) -> Value {
    if !root.is_absolute() {
        return json!([]);
    }
    let mut results = master(root).into_iter().collect::<Vec<_>>();
    if let Some(local) = local {
        manager(root, local, &mut results);
    }
    results.extend(rhi(
        root,
        local,
        scan["chosen"]["path"].as_str().map(Path::new),
    ));
    if !own && results.is_empty() {
        let reshade = &scan["reshade"];
        let exe = scan["chosen"]["rel"].as_str().filter(|s| !s.is_empty());
        if reshade["installed"] == true && reshade["kind"] != "vulkan-layer" {
            let hook = reshade["file"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("ReShade");
            let ver = reshade["version"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| format!(" {s}"))
                .unwrap_or_default();
            results.push(json!({"id":"unrecorded-reshade","tool":"外部 ReShade","route":hook,"exe":exe,"date":null,"filesCount":1,
                "summary":format!("检测到非本软件记录的 ReShade{ver}（{hook}），应用配置前建议核对备份预览。")}));
        } else if scan["chosen"]["hasOptiScalerConfig"] == true {
            results.push(json!({"id":"unrecorded-optiscaler","tool":"外部 OptiScaler","route":"OptiScaler.ini","exe":exe,
                "date":null,"filesCount":1,"summary":"检测到非本软件记录的 OptiScaler 配置文件（OptiScaler.ini）。"}));
        }
    }
    Value::Array(results)
}

pub fn candidates(log: &str) -> Vec<String> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)Failed to load\s+(?:add-on from\s+)?(?:"(.+?\.addon(?:32|64))"|'(.+?\.addon(?:32|64))')\s+with error code 1114(?-u:\b)"#).unwrap()
    });
    static ALLOWED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i-u)^(?:renodx-dlss[\w.-]*\.addon64|(?:renodx-mfgunlock|dlss5-feed[\w.-]*|gitc-uplift)\.addon(?:32|64)|neuralmaster(?:-nvngx\.dll)?\.addon64)$").unwrap()
    });
    let mut addons = Vec::new();
    for line in log.lines().filter(|line| line.contains("1114")) {
        let Some(hit) = LINE.captures(line) else {
            continue;
        };
        let Some(path) = hit.get(1).or_else(|| hit.get(2)) else {
            continue;
        };
        let name = basename(Path::new(path.as_str()));
        if ALLOWED.is_match(name) {
            unique(&mut addons, name.to_owned());
        }
    }
    addons
}

pub fn early_load(root: &Path, scan: &Value, manifest: &Value) -> Value {
    if !root.is_absolute() {
        return json!({"needed":false,"addons":[],"targets":[]});
    }
    let mut targets = Vec::new();
    let mut addons = Vec::new();
    let exe = manifest["game"]["exe"]
        .as_str()
        .and_then(|v| storage::checked_child(root, v).ok())
        .or_else(|| scan["chosen"]["path"].as_str().map(PathBuf::from));
    let dir = exe.as_deref().and_then(Path::parent).unwrap_or(root);
    let since = chrono::DateTime::parse_from_rfc3339(text(&manifest["date"]))
        .ok()
        .map(|t| t.timestamp_millis())
        .unwrap_or_default();
    for folder in [dir.to_owned(), dir.join("host64")] {
        let Some(log) = child(root, &folder.join("ReShade.log")) else {
            continue;
        };
        let Ok(stat) = log.metadata() else {
            continue;
        };
        let modified = stat
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|t| t.as_millis() as i64)
            .unwrap_or_default();
        if !stat.is_file() || (since > 0 && modified < since - 2000) {
            continue;
        }
        let Some(log) = logs::tail(&log) else {
            continue;
        };
        let Some(config) = child(root, &folder.join("ReShade.ini")) else {
            continue;
        };
        let config_text = ini::read(&config);
        let already = ini::get(&config_text, "ADDON", "LoadFromDllMain")
            .unwrap_or_default()
            .split(',')
            .map(|s| {
                let s = s.trim();
                s.strip_prefix(".\\")
                    .or_else(|| s.strip_prefix("./"))
                    .unwrap_or(s)
                    .to_ascii_lowercase()
            })
            .collect::<Vec<_>>();
        let missing = candidates(&log)
            .into_iter()
            .filter(|name| {
                folder.join(name).exists() && !already.contains(&name.to_ascii_lowercase())
            })
            .collect::<Vec<_>>();
        if missing.is_empty() {
            continue;
        }
        targets.push(json!({"iniPath":config,"iniRel":relative(root,&config),"addons":missing}));
        for name in missing {
            unique(&mut addons, name);
        }
    }
    json!({"needed":!targets.is_empty(),"addons":addons,"targets":targets})
}

/// Called inside the same managed transaction used to produce the preview.
/// A foreign installation keeps its own ownership. Do not create a receipt
/// solely to update its ReShade.ini.
pub fn apply_early_load(tx: &mut storage::transaction::Transaction) -> anyhow::Result<Value> {
    let root = tx.root().to_owned();
    let manifest = tx.active_manifest()?.unwrap_or_default();
    let preferred = manifest["game"]["exe"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|rel| tx.safe(rel))
        .transpose()?;
    let scan = super::inspection::scan_game(&root, preferred.as_deref());
    let chosen = &scan["chosen"];
    let exe = preferred
        .as_deref()
        .or_else(|| chosen["path"].as_str().map(Path::new));
    let check = early_load(&root, &scan, &manifest);
    let targets = check["targets"].as_array().map_or(&[][..], Vec::as_slice);
    if targets.is_empty() {
        return Ok(json!({"ok":true,"changed":0,"addons":[]}));
    }
    storage::preflight::assert_game_closed(&root, exe)?;
    let mut active = if manifest.is_object() {
        let api = manifest["game"]["api"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| chosen["api"].as_str())
            .unwrap_or("dxgi");
        Some(tx.begin_manifest(exe.unwrap_or(&root.join("Game.exe")), api, false)?)
    } else {
        None
    };
    for target in targets {
        let path = tx.safe(text(&target["iniRel"]))?;
        let mut content = if tx.exists(&path) {
            ini::decode(&tx.read(&path)?)
        } else {
            String::new()
        };
        for item in target["addons"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            content = ini::set_early_addon(&content, item, true);
        }
        if let Some(receipt) = active.as_mut() {
            tx.write_tracked(
                receipt,
                &path,
                content.as_bytes(),
                &json!({"kind":"config"}),
            )?;
        } else {
            tx.write(&path, content.as_bytes())?;
        }
    }
    if let Some(receipt) = active {
        tx.save_manifest(&receipt)?;
    }
    Ok(json!({"ok":true,"changed":targets.len(),"addons":check["addons"]}))
}
