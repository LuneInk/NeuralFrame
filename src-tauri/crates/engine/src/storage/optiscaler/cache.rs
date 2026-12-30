//! Verify loose OptiScaler files and private Streamline dependencies both
//! after extraction and during an independent, read-only game preview.
use super::*;
use crate::storage::{journal::JournalError, proof, replace};
use anyhow::{Context, ensure};

fn invalid() -> anyhow::Error {
    JournalError::Rejected("errOptiPayload", "OptiScaler 安装包缺失或校验失败。".into()).into()
}

pub fn validate_payload(root: &Path, release: &Value) -> Result<()> {
    let layout = &release["layout"];
    if let Some(files) = layout["files"].as_array() {
        ensure!(!files.is_empty(), invalid());
        for file in files {
            ensure!(matches(&child(root, text(&file["path"]))?, file), invalid());
        }
        return Ok(());
    }
    ensure!(
        matches(&child(root, "OptiScaler.dll")?, &release["host"]),
        invalid()
    );
    if release["forwarder"].is_object() {
        ensure!(
            matches(
                &child(root, text(&layout["forwarder"]))?,
                &release["forwarder"]
            ),
            invalid()
        );
    }
    for name in rows(&catalog::PINS["libraries"]) {
        let path = child(root, &format!("OptiScaler/{}", text(name)))?;
        ensure!(
            Pe::open(&path)
                .ok()
                .flatten()
                .and_then(|pe| pe.bitness(true, false))
                == Some(64),
            invalid()
        );
    }
    let docs = [
        "OptiScaler.ini",
        text(&layout["notes"]),
        text(&layout["gpl"]),
    ];
    for name in docs
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .chain(
            rows(&layout["licenses"])
                .iter()
                .map(|s| format!("Licenses/{}", text(s))),
        )
    {
        ensure!(child(root, &name)?.is_file(), invalid());
    }
    Ok(())
}

fn verify(root: &Path, release: &Value, mode: &str) -> Result<bool> {
    let hash = text(&release["sha256"]);
    let archive = || {
        let mut name = root.as_os_str().to_owned();
        name.push(".zip");
        sha256(Path::new(&name)).is_ok_and(|s| s == hash)
    };
    if mode == "archive" {
        return Ok(archive());
    }
    ensure!(matches!(mode, "cache" | "prepare" | "payload"), invalid());
    let expected = &release["layout"]["files"];
    if mode == "cache" && (!archive() || !proof::valid(root, hash, rows(expected))) {
        return Ok(false);
    }
    if !expected.is_array() {
        validate_payload(root, release)?
    }
    let companion = &release["layout"]["streamline"];
    if companion.is_object() && companion["embedded"] != true {
        ensure!(!rows(&companion["files"]).is_empty(), "私有运行库清单无效");
        for file in rows(&companion["files"]) {
            let name = text(&file["path"]);
            let path = child(root, name)?;
            ensure!(
                path.symlink_metadata()?.is_file()
                    && !replace::linked(&path)
                        .with_context(|| format!("私有运行库或许可文件无效：{name}"))?,
                "私有运行库或许可文件不能为共享链接：{name}"
            );
        }
    }
    if mode == "prepare" {
        proof::save(root, hash, rows(expected))?
    }
    Ok(true)
}

pub fn verify_cache(base: &Path, release: &Value, mode: &str) -> Result<bool> {
    match verify(base, release, mode) {
        Err(_) if mode == "cache" => Ok(false),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn cache_refuses_linked_private_libraries_even_when_bytes_match() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("OptiScaler-1.2");
        let file = root.join("private.dll");
        let archive = temp.path().join("OptiScaler-1.2.zip");
        fs::create_dir(&root).unwrap();
        fs::write(&file, b"private").unwrap();
        fs::write(&archive, b"archive").unwrap();
        let pin = json!({"path":"private.dll","size":7,"sha256":sha256(&file).unwrap()});
        let release = json!({"sha256":sha256(&archive).unwrap(),"layout":{"files":[pin],"streamline":{"files":[pin]}}});
        assert!(verify_cache(&root, &release, "prepare").unwrap());
        assert!(verify_cache(&root, &release, "cache").unwrap());
        fs::hard_link(&file, temp.path().join("shared.dll")).unwrap();
        assert!(!verify_cache(&root, &release, "cache").unwrap());
        assert!(verify_cache(&root, &release, "prepare").is_err());
    }
}
