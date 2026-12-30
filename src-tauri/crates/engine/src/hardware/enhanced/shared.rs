//! Shared game configuration and ownership checks for optional routes.
use super::ownership::{added, hash, replaced};
mod control;
use super::{component_route, ini, items, same, string};
use crate::{
    components,
    storage::transaction::{Transaction, original_path},
};
use anyhow::{Result, bail, ensure};
use control::Plan;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

fn key(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

enum Encoding {
    Utf8,
    Utf8Bom,
    Wide,
    Latin1,
}

pub(super) struct ConfigText {
    pub text: String,
    encoding: Encoding,
}

impl ConfigText {
    pub fn parse(path: &Path, bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= 4 * 1024 * 1024,
            "配置文件无效：{}",
            path.display()
        );
        let wide = bytes.starts_with(&[0xff, 0xfe]);
        let latin = !wide
            && path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("dlssg_sm86.ini"))
            && std::str::from_utf8(bytes).is_err();
        let (text, encoding) = if latin {
            (
                bytes.iter().copied().map(char::from).collect::<String>(),
                Encoding::Latin1,
            )
        } else {
            (
                ini::decode(bytes),
                if wide {
                    Encoding::Wide
                } else if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
                    Encoding::Utf8Bom
                } else {
                    Encoding::Utf8
                },
            )
        };
        ensure!(
            !text.contains('\0') && (!wide || bytes.len() % 2 == 0),
            "配置文件编码无效：{}",
            path.display()
        );
        Ok(Self { text, encoding })
    }
    pub fn encode(self) -> Vec<u8> {
        match self.encoding {
            Encoding::Wide => [0xff, 0xfe]
                .into_iter()
                .chain(self.text.encode_utf16().flat_map(u16::to_le_bytes))
                .collect(),
            Encoding::Latin1 => self.text.encode_utf16().map(|v| v as u8).collect(),
            Encoding::Utf8Bom => [0xef, 0xbb, 0xbf]
                .into_iter()
                .chain(self.text.into_bytes())
                .collect(),
            Encoding::Utf8 => self.text.into_bytes(),
        }
    }
}

pub(super) fn external_owners(
    tx: &Transaction,
    exe: &Path,
    files: &[PathBuf],
) -> Result<HashSet<String>> {
    let root = tx.root();
    let mut dirs = HashSet::from([exe.parent().unwrap_or(root).to_owned()]);
    for file in files {
        for dir in file.ancestors().skip(1) {
            if dir == root || !dir.starts_with(root) || !dirs.insert(dir.to_owned()) {
                break;
            }
        }
    }
    dirs.insert(root.to_owned());
    let mut owners = HashSet::new();
    for dir in dirs {
        for id in ["", "sr", "rr", "fg", "streamline", "encorefg"] {
            let name = if id.is_empty() {
                r".rtx-fg-v3\install.json".to_owned()
            } else {
                format!(r".rtx-fg-runtimes\{id}\ownership.json")
            };
            let file = tx.safe(&tx.relative(&dir.join(name))?)?;
            if !tx.exists(&file) {
                continue;
            }
            ensure!(
                tx.is_file(&file)
                    && tx
                        .effective(&file)
                        .is_none_or(|p| p.metadata().is_ok_and(|m| m.len() <= 1048576)),
                "无法核对 RTXManager 的运行库记录：{}",
                file.display()
            );
            let data = tx.read_json(&file)?;
            let mut names = vec![];
            if id.is_empty() {
                names.extend(
                    data["hashes"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(name, _)| name.as_str()),
                );
            } else {
                ensure!(
                    data["entries"].is_array(),
                    "无法核对 RTXManager 的运行库记录：{}",
                    file.display()
                );
                names.extend(
                    items(&data["entries"])
                        .iter()
                        .map(|row| string(&row["path"])),
                );
            }
            for name in names {
                owners.insert(key(&std::path::absolute(dir.join(name))?));
            }
        }
    }
    Ok(owners)
}

fn yanyun_owner(tx: &Transaction, host: &Path) -> Option<&'static str> {
    let dir = host.parent()?;
    let kit = |p: &Path| {
        matches!(
            p.file_name()?.to_str()?.to_ascii_lowercase().as_str(),
            "dxgi.dll" | "nvngx_dlssnr.dll" | "optiscaler.ini"
        )
        .then_some(())
    };
    kit(host)?;
    let check = || -> Result<bool> {
        let file =
            tx.safe(&tx.relative(&dir.join(r".rtx-fg-runtimes\yanyun-nr\ownership.json"))?)?;
        if !tx.exists(&file) {
            return Ok(false);
        }
        ensure!(
            tx.is_file(&file)
                && tx
                    .effective(&file)
                    .is_none_or(|p| p.metadata().is_ok_and(|m| m.len() <= 128 * 1024)),
            "invalid owner"
        );
        let data = tx.read_json(&file)?;
        let game = Path::new(string(&data["game"]));
        let entries = items(&data["entries"]);
        ensure!(
            data["schema"] == 1
                && data["kind"] == "yanyun-nr"
                && data.get("complete").is_none_or(Value::is_boolean)
                && same(string(&data["directory"]), &key(dir))
                && game.parent().is_some_and(|p| key(p) == key(dir))
                && matches!(
                    game.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .as_str(),
                    "wwm.exe" | "yysls.exe"
                )
                && (1..=3).contains(&entries.len()),
            "invalid owner"
        );
        let mut paths = HashSet::new();
        for entry in entries {
            let file = Path::new(string(&entry["path"]));
            let digest = |v: &Value| components::digest_id(&string(v).to_ascii_lowercase());
            ensure!(
                file.parent().is_some_and(|p| key(p) == key(dir))
                    && kit(file).is_some()
                    && digest(&entry["installed"])
                    && [&entry["previous"], &entry["original"]]
                        .into_iter()
                        .all(|v| v.is_null() || digest(v))
                    && paths.insert(key(file)),
                "invalid owner"
            );
        }
        Ok(paths.contains(&key(host)))
    };
    match check() {
        Ok(false) => None,
        Ok(true) => Some("RTXManager 燕云套件"),
        Err(_) => Some("RTXManager 燕云套件归属记录待核对"),
    }
}

pub(super) fn assert_host_unclaimed(tx: &Transaction, exe: &Path, path: &Path) -> Result<()> {
    if let Some(owner) = yanyun_owner(tx, path) {
        bail!("{owner} · {}", tx.relative(path)?);
    }
    let receipt =
        tx.safe(&tx.relative(&path.with_file_name(r".rtx-fg-v3\mfg-optiscaler-host.json"))?)?;
    ensure!(
        !tx.exists(&receipt)
            && !external_owners(tx, exe, std::slice::from_ref(&path.to_owned()))?
                .contains(&key(path)),
        "RTXManager 正在管理此宿主，请先在其中还原。"
    );
    Ok(())
}
pub(super) fn check_owned(tx: &Transaction, manifest: &Value) -> Result<()> {
    let route = string(&manifest["route"]);
    let graphics = &manifest["graphicsRoute"];
    let mut files = json!({});
    if component_route(route) || route == "hud" {
        ensure!(
            graphics["files"].is_object(),
            "缺少安装文件归属记录，请保留备份。"
        );
        files = graphics["files"].clone();
    }
    for (rel, sha) in manifest["performanceMonitor"]["files"]
        .as_object()
        .into_iter()
        .flatten()
    {
        files[rel] = sha.clone();
    }
    for (rel, sha) in files.as_object().into_iter().flatten() {
        let file = tx.safe(rel)?;
        ensure!(
            !tx.exists(&file) || hash(tx, &file)? == *sha,
            "部署后文件已变化，请先处理：{rel}"
        );
    }
    let mut originals = graphics["nativeFiles"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.as_str(), v))
        .collect::<Vec<_>>();
    if !originals.is_empty() {
        let files = originals
            .iter()
            .map(|(rel, _)| tx.safe(rel))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let exe = tx.safe(string(&manifest["game"]["exe"]))?;
        let claimed = external_owners(tx, &exe, &files)?;
        ensure!(
            !files.iter().any(|file| claimed.contains(&key(file))),
            "已有原生运行库被 RTXManager 接管。"
        );
    }
    let host = &graphics["hostUpgrade"];
    if host.is_object() {
        let rel = string(&host["rel"]);
        let path = tx.safe(rel)?;
        let exe = tx.safe(string(&manifest["game"]["exe"]))?;
        assert_host_unclaimed(tx, &exe, &path)?;
        originals.push((rel, host));
    }
    for (rel, record) in originals {
        if record["original"].is_null() && added(manifest, rel) {
            continue;
        }
        let original = original_path(tx.root(), manifest, rel)?;
        ensure!(
            replaced(manifest, rel).is_some()
                && tx.exists(&original)
                && hash(tx, &original)? == record["original"],
            "原件备份与部署记录不一致：{rel}"
        );
    }
    Ok(())
}

fn shared<'a>(manifest: &'a Value, rel: &str) -> Option<&'a Value> {
    [&manifest["performanceMonitor"], &manifest["graphicsRoute"]]
        .into_iter()
        .map(|entry| &entry["shared"][rel])
        .find(|record| record.is_object())
}

pub fn is_shared_config(tx: &Transaction, manifest: &Value, rel: &str) -> bool {
    if !matches!(control::plan(tx, manifest, rel), Ok(Plan::Normal)) {
        return true;
    }
    let Some(record) = shared(manifest, rel) else {
        return false;
    };
    let Ok(target) = tx.safe(rel) else {
        return true;
    };
    tx.exists(&target)
        && (record["edited"] == true
            || !hash(tx, &target).is_ok_and(|value| value == record["installed"]))
}

pub fn restore_shared_config(tx: &mut Transaction, manifest: &Value, rel: &str) -> Result<bool> {
    match control::plan(tx, manifest, rel)? {
        Plan::Normal => {}
        Plan::Keep => return Ok(true),
        Plan::Edit {
            file,
            expected,
            bytes,
        } => {
            tx.assert_file_state(&file, &expected.into())?;
            tx.write(&file, &bytes)?;
            return Ok(true);
        }
        Plan::Move {
            file,
            expected,
            dest,
            bytes,
        } => {
            ensure!(
                !tx.exists(&dest) && tx.is_file(&file) && tx.digest(&file)? == expected,
                "配置文件在还原期间已变化，已停止还原并保留现场。"
            );
            tx.write_vacant(&dest, &bytes)?;
            ensure!(
                tx.digest(&dest)? == components::hash(&bytes),
                "配置文件在写入后已变化，已停止还原并保留现场。"
            );
            return Ok(true);
        }
    }
    let Some(record) = shared(manifest, rel) else {
        return Ok(false);
    };
    let target = tx.safe(rel)?;
    if !tx.exists(&target)
        || (record["edited"] != true && hash(tx, &target)? == record["installed"])
    {
        return Ok(false);
    }
    let bytes = tx.read(&target)?;
    let mut config = ConfigText::parse(&target, &bytes)?;
    let mut created = items(&record["created"])
        .iter()
        .map(|s| string(s).to_owned())
        .collect::<Vec<_>>();
    for field in items(&record["fields"]) {
        let section = string(&field["section"]);
        let key = string(&field["key"]);
        if ini::get(&config.text, section, key) == field["value"].as_str() {
            config.text = ini::edit_field(
                &config.text,
                section,
                key,
                field["before"].as_str(),
                &mut created,
            );
        }
    }
    let output = config.encode();
    if output != bytes {
        tx.assert_file_state(&target, &components::hash(&bytes).into())?;
        tx.write(&target, &output)?;
    }
    Ok(true)
}
