use super::*;
use crate::{hardware::enhanced, pe::Pe, runtime};
use std::sync::LazyLock;

pub fn check_consumer(
    tx: &Transaction,
    manifest: &Value,
    rel: &str,
    replaced: Option<&Value>,
    legacy: bool,
) -> Result<()> {
    let file = tx.safe(rel)?;
    let name = file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if !matches!(
        name.as_str(),
        "renodx-dlss.addon64"
            | "renodx-dlss5.addon64"
            | "dlss5-feed.addon32"
            | "dlss5-feed.addon64"
    ) {
        return Ok(());
    }
    let normalized = journal::normalize(rel)?.to_lowercase();
    let expected = &manifest["neuralConsumers"][&normalized];
    if (!legacy && expected.is_null()) || !tx.exists(&file) {
        return Ok(());
    }
    let current = tx.digest(&file)?;
    if *expected == current {
        return Ok(());
    }
    if let Some(row) = replaced {
        let backup = original_path(tx.root(), manifest, text(&row["rel"]))?;
        if tx.is_file(&backup) && tx.digest(&backup)? == current {
            return Ok(());
        }
    }
    if expected.is_null() {
        let revision = rows(&manifest["componentHistory"])
            .iter()
            .rev()
            .find_map(|rev| {
                rows(&rev["files"])
                    .iter()
                    .find(|item| {
                        journal::normalize(text(&item["rel"]))
                            .is_ok_and(|v| v.to_lowercase() == normalized)
                    })
                    .and_then(|file| file["after"].as_str())
            });
        let known = revision.map_or_else(
            || {
                rows(&runtime::catalog()["packs"])
                    .iter()
                    .flat_map(|pack| rows(&pack["files"]))
                    .any(|item| {
                        item["sha256"] == current
                            && Path::new(text(&item["path"]))
                                .file_name()
                                .is_some_and(|file| file.eq_ignore_ascii_case(&name))
                    })
            },
            |hash| hash == current,
        );
        if known {
            return Ok(());
        }
    }
    Err(interrupted(format!("神经渲染插件已被其他工具更改：{rel}")))
}

pub(crate) fn encore(tx: &Transaction, manifest: &Value) -> Result<()> {
    if manifest["route"] != "encore" {
        return Ok(());
    }
    let files = manifest["encore"]["files"].as_object().ok_or_else(|| {
        JournalError::Rejected(
            "errEncore",
            "Encore 文件归属记录无效，已保留现有文件。".into(),
        )
    })?;
    for (rel, hash) in files {
        let path = tx.safe(rel)?;
        if !tx.exists(&path)
            || path
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("rtx-encore.jsonc"))
        {
            continue;
        }
        if !tx.is_file(&path) || !journal::valid_hash(hash) || *hash != tx.digest(&path)? {
            return Err(JournalError::Rejected("errEncore",format!("Encore 文件在部署后已被其他操作修改，已停止还原并保留该文件：{rel}。请先在原工具中处理该文件。")).into());
        }
    }
    Ok(())
}

pub(crate) fn opti(tx: &Transaction, manifest: &Value) -> Result<()> {
    if !manifest["optiscaler"].is_object() {
        return Ok(());
    }
    let exe = tx.safe(text(&manifest["game"]["exe"]))?;
    let dir = exe.parent().ok_or_else(invalid)?;
    let managed: HashSet<_> = rows(&manifest["added"])
        .iter()
        .chain(rows(&manifest["replaced"]).iter().map(|v| &v["rel"]))
        .map(text)
        .collect();
    let forwarder = child(dir, "nvngx.dll_dlssnr.dll")?;
    let rel = tx.relative(&forwarder)?;
    if tx.exists(&forwarder) && managed.contains(rel.as_str()) {
        let release = optiscaler::releases()
            .iter()
            .find(|r| r["version"] == manifest["optiscaler"]["version"]);
        let hash = tx.digest(&forwarder)?;
        if !release.is_some_and(|r| r["forwarder"]["sha256"] == hash) {
            return Err(JournalError::Rejected(
                "errOptiConflict",
                format!("OptiScaler 配套文件与所选构建不符：{rel}"),
            )
            .into());
        }
    }
    let editable = tx.relative(&child(dir, "OptiScaler/dlssg_sm86/dlssg_sm86.ini")?)?;
    for (rel, hash) in manifest["optiscaler"]["fixedFiles"]
        .as_object()
        .into_iter()
        .flatten()
    {
        if !managed.contains(rel.as_str()) || *rel == editable {
            continue;
        }
        let file = tx.safe(rel)?;
        if tx.exists(&file) && *hash != tx.digest(&file)? {
            return Err(JournalError::Rejected(
                "errOptiConflict",
                format!("OptiScaler 配套文件已被修改：{rel}"),
            )
            .into());
        }
    }
    Ok(())
}

pub(super) fn verify(tx: &Transaction, manifest: &Value) -> Result<()> {
    encore(tx, manifest)?;
    opti(tx, manifest)?;
    enhanced::assert_owned_files(tx, manifest)
}

pub(super) fn remove_generated_loader(tx: &mut Transaction, manifest: &Value) -> Result<()> {
    static HISTORY: LazyLock<Value> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../../../../src/core/anr-previous.json"))
            .expect("legacy ANR files")
    });
    let route = text(&manifest["route"]);
    let record = &manifest["graphicsRoute"];
    let dir = match route {
        "anr" => child(
            tx.safe(text(&manifest["game"]["exe"]))?
                .parent()
                .ok_or_else(invalid)?,
            "OptiScaler/custom/Apex Neural Rendering FG/dlssg",
        )?,
        "anr-addon" if record["providerDir"].is_string() => {
            child(&tx.safe(text(&record["providerDir"]))?, "dlssg")?
        }
        _ => return Ok(()),
    };
    let folder = tx.relative(&dir)?;
    let core = tx.relative(&dir.join("nvngx_dlssg.dll"))?;
    let generated = record["generatedLoader"].as_bool().unwrap_or_else(|| {
        rows(&manifest["addedDirs"])
            .iter()
            .any(|item| *item == folder)
    });
    if !generated || !rows(&manifest["added"]).iter().any(|item| *item == core) {
        return Ok(());
    }
    let hash = &record["files"][&core];
    let known = journal::valid_hash(hash)
        && (*hash == "be9a9c4f21c89cbae993f1c2f5df0685e3f530bf9f2e565e22958dd062c9c12c"
            || HISTORY
                .as_object()
                .into_iter()
                .flat_map(|map| map.values())
                .any(|row| row["nvngx_dlssg.dll"] == *hash)
            || rows(&runtime::catalog()["packs"])
                .iter()
                .filter(|p| p["id"] == "anr" || p["id"] == "anr-addon")
                .flat_map(|p| rows(&p["files"]))
                .any(|item| {
                    text(&item["path"]).ends_with("/nvngx_dlssg.dll") && item["sha256"] == *hash
                }));
    let loader = child(&dir, "anr-vkloader.dll")?;
    if known
        && let Some(file) = tx.effective(&loader)
        && file.metadata()?.len() <= 32 * 1024 * 1024
        && let Some(mut pe) = Pe::open(&file)?
        && pe.bitness(true, false) == Some(64)
        && pe.has_exports(
            &["vkGetInstanceProcAddr".into(), "vkGetDeviceProcAddr".into()],
            Some("vulkan-1.dll"),
        )
    {
        tx.remove(&loader)?;
    }
    Ok(())
}
