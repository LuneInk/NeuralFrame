//! Resolve mirror choices only from a trusted upstream artifact. A fallback
//! restarts verification of the same pinned size and digest.
use super::{Asset, Progress};
use crate::{
    components::{digest_id, safe},
    storage,
};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;
use url::Url;

pub(crate) fn decoded(s: &str) -> Option<String> {
    let mut result = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let n = u8::from_str_radix(s.get(i + 1..i + 3)?, 16).ok()?;
            result.push(n);
            i += 3;
        } else {
            result.push(bytes[i]);
            i += 1
        }
    }
    String::from_utf8(result).ok()
}
fn public(url: &Url) -> bool {
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
}
pub fn allowed_asset(address: &str, repo: &str, tag: Option<&str>, name: Option<&str>) -> bool {
    let Ok(u) = Url::parse(address) else {
        return false;
    };
    if !public(&u)
        || u.host_str() != Some("github.com")
        || u.port().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return false;
    }
    let Some(asset) = u
        .path()
        .strip_prefix(&format!("/{repo}/releases/download/"))
        .and_then(decoded)
    else {
        return false;
    };
    if asset.chars().any(|c| c.is_ascii_control() || c == '\\')
        || asset.split('/').any(|p| matches!(p, "" | "." | ".."))
    {
        return false;
    }
    match (tag, name) {
        (None, None) => asset.contains('/'),
        (Some(t), Some(n)) => !n.contains('/') && asset == format!("{t}/{n}"),
        _ => false,
    }
}
pub fn source_urls(original: &str, options: &Value) -> Result<Vec<String>> {
    let prefix = options
        .as_str()
        .or_else(|| options["mirror"].as_str())
        .unwrap_or_default();
    let mut urls = vec![original.to_owned()];
    if prefix.is_empty() {
        return Ok(urls);
    }
    let invalid = || anyhow!("无效的下载镜像地址");
    let base = Url::parse(prefix).map_err(|_| invalid())?;
    let url = Url::parse(original).map_err(|_| invalid())?;
    ensure!(
        public(&base) && base.query().is_none() && base.fragment().is_none(),
        "镜像必须使用不含账号信息的 HTTPS 前缀"
    );
    if public(&url)
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "codeload.github.com"
                    | "media.githubusercontent.com"
                    | "raw.githubusercontent.com"
            )
        )
    {
        let address = Url::parse(&format!(
            "{}/{}",
            base.as_str().trim_end_matches('/'),
            url.as_str()
        ))
        .map_err(|_| invalid())?;
        if address.as_str() != original {
            urls.insert(
                usize::from(options["priority"] == "official"),
                address.into(),
            );
        }
    }
    Ok(urls)
}
fn purge(dir: &Path) -> Result<()> {
    if !dir.try_exists()? {
        return Ok(());
    }
    storage::verify_parents(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some((a, b)) = name
            .to_str()
            .and_then(|n| n.strip_suffix(".part"))
            .and_then(|s| s.split_once('-'))
            && a.parse::<u64>().is_ok()
            && b.parse::<u64>().is_ok()
            && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    let _ = fs::remove_dir(dir);
    Ok(())
}
pub fn sweep(cache: &Path) {
    let Ok(root) = safe(cache, "partial-downloads") else {
        return;
    };
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        if e.file_name().to_str().is_some_and(digest_id)
            && e.file_type().is_ok_and(|t| t.is_dir())
            && e.metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > Duration::from_secs(86400))
        {
            let _ = purge(&e.path());
        }
    }
}

pub struct Transfer {
    pub stop: AtomicBool,
    pub discard: AtomicBool,
    cancellation: watch::Sender<bool>,
}
impl Default for Transfer {
    fn default() -> Self {
        Self {
            stop: AtomicBool::new(false),
            discard: AtomicBool::new(false),
            cancellation: watch::channel(false).0,
        }
    }
}
impl Transfer {
    pub fn cancel(&self, discard: bool) {
        if discard {
            self.discard.store(true, Ordering::Release)
        }
        self.stop.store(true, Ordering::Release);
        self.cancellation.send_replace(true);
    }
    pub fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "组件下载已取消，游戏文件未修改。");
        Ok(())
    }
    pub fn receiver(&self) -> watch::Receiver<bool> {
        self.cancellation.subscribe()
    }
    pub fn fetch(
        &self,
        asset: &Value,
        cache: &Path,
        dest: &Path,
        options: &Value,
        mut progress: impl FnMut(Value),
    ) -> Result<()> {
        self.check()?;
        let sha = asset["sha256"]
            .as_str()
            .filter(|s| digest_id(s))
            .ok_or_else(|| anyhow!("组件下载大小或 SHA-256 无效。"))?;
        let total = asset["size"].as_u64().unwrap_or_default();
        ensure!(
            (1..=512 * 1024 * 1024).contains(&total),
            "组件下载大小或 SHA-256 无效。"
        );
        let parent = dest.parent().ok_or_else(|| anyhow!("无效的下载目录"))?;
        storage::verify_parents(parent)?;
        fs::create_dir_all(parent)?;
        let urls = source_urls(asset["url"].as_str().unwrap_or_default(), options)?;
        let mut last = String::new();
        for (i, url) in urls.iter().enumerate() {
            self.check()?;
            let source = Url::parse(url)?.host_str().unwrap_or_default().to_owned();
            let reason = if i > 0 {
                format!("上一个来源失败：{last}，已回退")
            } else if urls.len() == 1 {
                "GitHub 直连".into()
            } else if options["priority"] == "official" {
                "GitHub 优先".into()
            } else {
                "镜像优先".into()
            };
            let status = Arc::new(Progress::default());
            let notify = |progress: &mut dyn FnMut(Value), loaded: u64, connections: u32| {
                progress(
                    json!({"stage":"download","source":source,"sourceReason":reason,"connections":connections,"loaded":loaded,"total":total}),
                );
            };
            notify(&mut progress, 0, 0);
            let spec = Asset {
                url: url.clone(),
                sha256: sha.to_owned(),
                size: total,
                cache_root: cache.to_owned(),
                destination: PathBuf::from(dest),
            };
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let result = runtime.block_on(async {
                let operation = spec.receive(status.clone(), self.receiver());
                tokio::pin!(operation);
                let mut prev = (0, 0);
                loop {
                    tokio::select! {
                        result=&mut operation=>break result,
                        _=tokio::time::sleep(Duration::from_millis(150))=>{
                            let state=status.snapshot();
                            if state!=prev{notify(&mut progress,state.0,state.1);prev=state}
                        }
                    }
                }
            });
            match result {
                Ok(()) => {
                    notify(&mut progress, total, 0);
                    return Ok(());
                }
                Err(_) if self.cancelled() => {
                    if self.discard.load(Ordering::Acquire) {
                        purge(&safe(cache, &format!("partial-downloads/{sha}"))?)?;
                    }
                    self.check()?
                }
                Err(e)
                    if matches!(
                        e.code,
                        "EIO"
                            | "ENOENT"
                            | "EEXIST"
                            | "EBUSY"
                            | "ENOSPC"
                            | "EACCES"
                            | "invalidAsset"
                    ) =>
                {
                    bail!(e.message)
                }
                Err(e) => last = e.message,
            }
        }
        bail!(last)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_match_includes_tag_and_name_and_rejects_invalid_members() {
        let base = "https://github.com/example/repo/releases/download/";
        let valid = format!("{base}v2.3/a%20b.zip");
        assert!(allowed_asset(
            &valid,
            "example/repo",
            Some("v2.3"),
            Some("a b.zip")
        ));
        for path in [
            "v2.3/a%00x",
            "v2/%5c..",
            "v2/%2f/x",
            "v2/file?secret=a",
            "v2/file#fragment",
            "v2/%GG",
        ] {
            assert!(!allowed_asset(
                &format!("{base}{path}"),
                "example/repo",
                None,
                None
            ))
        }
        assert_eq!(
            source_urls(&valid, &json!("https://mirror.example/a")).unwrap(),
            [format!("https://mirror.example/a/{valid}"), valid.clone()]
        );
        assert!(source_urls(&valid, &json!("http://mirror.example/")).is_err());
    }
}
