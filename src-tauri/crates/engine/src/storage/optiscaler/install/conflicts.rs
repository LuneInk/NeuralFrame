use super::*;
use crate::storage::{journal::key, transaction::original_path};
use std::collections::{BTreeSet, HashSet};

pub(super) fn forwarder(tx: &Transaction, dir: &Path, manifest: &Value) -> Result<Option<String>> {
    let file = child(dir, FORWARDER)?;
    if !tx.exists(&file) {
        return Ok(None);
    }
    let rel = tx.relative(&file)?;
    let expected = releases()
        .iter()
        .find(|r| r["version"] == manifest["optiscaler"]["version"])
        .and_then(|r| r["forwarder"]["sha256"].as_str());
    if let Some(hash) = expected
        && managed(manifest, &rel)
        && tx.digest(&file)? == hash
    {
        return Ok(Some(hash.to_owned()));
    }
    Err(conflict(format!(
        "OptiScaler 配套文件与所选构建不符：{rel}"
    )))
}
fn candidate(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    ext == "asi"
        || (matches!(ext, "dll" | "ini")
            && matches!(
                stem,
                "dxgi"
                    | "winmm"
                    | "version"
                    | "dbghelp"
                    | "dbgcore"
                    | "d3d12"
                    | "d3d11"
                    | "d3d9"
                    | "opengl32"
                    | "wininet"
                    | "winhttp"
                    | "nvngx"
                    | "nvapi64"
                    | "optiscaler"
            ))
}

/// A route change restores the original before installing. Inspect both the
/// managed namespace and the baseline, especially previously disabled loaders.
pub fn check_conflicts(
    tx: &Transaction,
    exe: &Path,
    manifest: &Value,
    api: &str,
    release: &Value,
) -> Result<()> {
    let bin = exe.parent().ok_or(JournalError::Unsafe)?;
    forwarder(tx, bin, manifest)?;
    let added: HashSet<_> = rows(&manifest["added"])
        .iter()
        .map(|v| key(Path::new(text(v))))
        .collect();
    let replaced: HashSet<_> = rows(&manifest["replaced"])
        .iter()
        .map(|v| key(Path::new(text(&v["rel"]))))
        .collect();
    let mut names = tx
        .read_dir(bin)?
        .into_iter()
        .filter_map(|file| {
            file.file_name()
                .map(|name| name.to_string_lossy().to_string())
        })
        .collect::<BTreeSet<_>>();
    names.extend(["dxgi.dll", "winmm.dll", "OptiScaler.ini"].map(String::from));
    for name in names {
        let lower = name.to_ascii_lowercase();
        if !candidate(&lower) {
            continue;
        }
        let path = child(bin, &name)?;
        let rel = tx.relative(&path)?;
        let id = key(Path::new(&rel));
        if added.contains(&id) {
            continue;
        }
        let file = if replaced.contains(&id) {
            original_path(tx.root(), manifest, &rel)?
        } else {
            path.clone()
        };
        if !tx.exists(&file) {
            continue;
        }
        if let Some(actual) = tx.effective(&file) {
            let version = Version::open(&actual);
            if lower == hook_for(api) && version.mentions("ReShade") {
                continue;
            }
            if matches!(lower.as_str(), "dbghelp.dll" | "dbgcore.dll")
                && version.mentions("Microsoft")
            {
                continue;
            }
        }
        return Err(conflict(format!(
            "Conflicting pre-existing file: {}. Restore/remove the other mod with its own installer first.",
            path.display()
        )));
    }
    let plugins = child(bin, "OptiScaler/plugins")?;
    if tx.exists(&plugins) {
        for path in tx.read_dir(&plugins)? {
            if path
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("dll") || v.eq_ignore_ascii_case("asi"))
                && !added.contains(&key(Path::new(&tx.relative(&path)?)))
            {
                return Err(conflict(
                    "Existing OptiScaler plugins need to be removed with their original installer first.",
                ));
            }
        }
    }
    if !release["layout"]["files"].is_array() {
        for name in rows(&catalog::PINS["libraries"]) {
            let file = child(bin, &format!("OptiScaler/{}", text(name)))?;
            let rel = tx.relative(&file)?;
            if !added.contains(&key(Path::new(&rel))) && tx.exists(&file) {
                return Err(conflict(format!(
                    "Pre-existing OptiScaler component: {rel}"
                )));
            }
        }
    }
    Ok(())
}
