//! Two passes: validate every member before creating anything, then stream
//! into exclusive staging files and publish only verified bytes.
use crate::storage::{self, checked_child};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use zip::{ZipArchive, unstable::read::ZipIterable};
const MAX_ENTRIES: usize = 4096;
const MAX_SIZE: u64 = 1 << 30;

fn check(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Acquire), "已取消解压");
    Ok(())
}

fn target(root: &Path, name: &str) -> Result<PathBuf> {
    ensure!(
        !name.chars().any(|c| c < ' ' || "<>\"|?*".contains(c)),
        "无效的组件路径"
    );
    checked_child(root, name).context("无效的组件路径")
}

pub fn unpack(file: &Path, root: &Path, cancel: &AtomicBool) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    check(cancel)?;
    storage::verify_parents(root)?;
    // Do not permit the archive to be rewritten between preflight and extraction.
    let mut input = BufReader::new(File::options().read(true).share_mode(1).open(file)?);
    let count = ZipIterable::try_new(&mut input, Default::default())?.len();
    ensure!(count <= MAX_ENTRIES, "组件解压大小超过限制");
    let mut zip = ZipArchive::new(input)?;
    ensure!(
        !zip.has_duplicate_names() && zip.len() == count,
        "组件压缩包包含重复路径"
    );
    let mut members = Vec::new();
    let mut paths = HashMap::new();
    let mut remaining = MAX_SIZE;
    for i in 0..count {
        check(cancel)?;
        let entry = zip.by_index_data(i)?;
        let name = entry.name()?.replace('\\', "/");
        let rel = name.strip_suffix('/').unwrap_or(&name);
        let file = target(root, rel)?;
        let attrs = entry.external_attributes();
        let kind = (attrs >> 16) & 0xf000;
        ensure!(kind != 0xa000, "组件压缩包不能包含符号链接");
        ensure!(matches!(kind, 0 | 0x4000 | 0x8000), "不支持的组件文件类型");
        ensure!(!entry.encrypted(), "不支持加密的组件压缩包");
        let directory = name.ends_with('/') || kind == 0x4000 || (kind == 0 && attrs & 0x10 != 0);
        ensure!(!directory || entry.size() == 0, "组件目录项无效");
        ensure!(
            matches!(
                entry.compression(),
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
            ),
            "不支持的压缩方式"
        );
        if let Ok(meta) = file.symlink_metadata() {
            ensure!(
                if directory {
                    meta.is_dir()
                } else {
                    meta.is_file()
                },
                "组件压缩包的文件与目录冲突"
            );
        }
        remaining = remaining
            .checked_sub(entry.size())
            .context("组件解压大小超过限制")?;
        ensure!(
            paths.insert(rel.to_lowercase(), directory).is_none(),
            "组件压缩包包含重复路径"
        );
        members.push((rel.to_owned(), directory, entry.size(), entry.crc32()));
    }
    for key in paths.keys() {
        for (end, _) in key.match_indices('/') {
            ensure!(
                paths.get(&key[..end]) != Some(&false),
                "组件压缩包的文件与目录冲突"
            );
        }
    }
    let mut buf = vec![0; 128 * 1024];
    for (i, (rel, directory, size, crc)) in members.into_iter().enumerate() {
        check(cancel)?;
        let dest = target(root, &rel)?;
        let parent = if directory {
            dest.as_path()
        } else {
            dest.parent().context("无效的组件路径")?
        };
        storage::verify_parents(parent)?;
        fs::create_dir_all(parent)?;
        storage::verify_parents(parent)?;
        target(root, &rel)?;
        if directory {
            continue;
        }
        let mut reader = zip.by_index(i)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        let mut left = size;
        let mut actual = flate2::Crc::new();
        loop {
            check(cancel)?;
            let n = reader.read(&mut buf).context("组件文件 CRC 校验失败")?;
            if n == 0 {
                break;
            }
            left = left.checked_sub(n as u64).context("组件解压大小超过限制")?;
            actual.update(&buf[..n]);
            temp.write_all(&buf[..n])?;
        }
        ensure!(left == 0 && actual.sum() == crc, "组件文件 CRC 校验失败");
        temp.flush()?;
        let path = temp.into_temp_path();
        check(cancel)?;
        storage::replace::publish_file(&path, &target(root, &rel)?)?;
    }
    Ok(())
}

pub(crate) fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) -> Result<()> {
    let mut rows = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    rows.sort_unstable_by_key(|r| r.file_name());
    for entry in rows {
        let file = entry.path();
        let rel = file
            .strip_prefix(root)?
            .to_str()
            .context("无效的组件路径")?
            .replace('\\', "/");
        let meta = entry.metadata()?;
        ensure!(!storage::is_redirect(&meta), "不能导入符号链接");
        target(root, &rel)?;
        if meta.is_dir() {
            collect(root, &file, files)?
        } else if meta.is_file() {
            files.push((rel, file))
        }
    }
    Ok(())
}
pub fn map_files(
    root: &Path,
    component: &str,
    mut required: Vec<String>,
    optional: Vec<String>,
) -> Result<Value> {
    let mut files = Vec::new();
    ensure!(
        !storage::is_redirect(&root.symlink_metadata()?),
        "不能导入符号链接"
    );
    collect(root, root, &mut files)?;
    let has = |name: &str| {
        files
            .iter()
            .any(|(_, p)| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
    };
    let mut mapped = json!({});
    if component == "optiscaler" {
        ensure!(has("OptiScaler.dll"), "未找到 OptiScaler.dll");
        for (rel, file) in files {
            if file.extension().is_some_and(|e| {
                ["dll", "ini", "txt", "md"]
                    .iter()
                    .any(|ext| e.eq_ignore_ascii_case(ext))
            }) {
                mapped[rel.replace('/', "\\")] = json!(file);
            }
        }
        return Ok(mapped);
    }
    ensure!(
        !required.is_empty(),
        "该组件需要通过配套包或组件发布记录入库"
    );
    if component == "mfg-universal" && has("rtxmfg.dll") && !has("mfgunlocker.dll") {
        required = vec!["RTXMFG.dll".into()];
    }
    for name in required.iter().chain(&optional) {
        let target = name.to_lowercase();
        let suffix = format!("/{target}");
        let mut matches = files.iter().filter(|(rel, _)| {
            let key = rel.to_lowercase();
            key == target || key.ends_with(&suffix)
        });
        let Some((_, first)) = matches.next() else {
            if !name.contains('/') && required.contains(name) {
                bail!("组件包缺少：{name}")
            }
            continue;
        };
        let mut hash = None;
        for (_, other) in matches {
            if hash.is_none() {
                hash = Some(storage::sha256(first)?);
            }
            ensure!(
                Some(storage::sha256(other)?) == hash,
                "组件包内存在多个不同版本：{name}"
            );
        }
        mapped[name] = json!(first);
    }
    Ok(mapped)
}
