//! Pinned component transfers. Only complete, verified staging files belong to
//! the caller. The partial cache is keyed solely by the expected SHA-256.
mod sources;
use crate::storage;
use reqwest::{Client, StatusCode, Url, header};
use serde::Serialize;
pub use sources::*;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};
use tokio::{
    sync::watch,
    task::JoinSet,
    time::{Instant, sleep_until},
};

#[cfg(test)]
mod tests;

const MIB: u64 = 1 << 20;
const IDLE: Duration = Duration::from_secs(60);
const INCOMPLETE: &str = "组件下载不完整，请重试。";
const MISMATCH: &str = "组件下载 SHA-256 不匹配，请重试。";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_ms: Option<u64>,
}
impl Failure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            status: None,
            retry_after_ms: None,
        }
    }
    fn network(e: reqwest::Error) -> Self {
        Self::new("interrupted", e.without_url().to_string())
    }
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        let code = match e.kind() {
            io::ErrorKind::NotFound => "ENOENT",
            io::ErrorKind::AlreadyExists => "EEXIST",
            io::ErrorKind::StorageFull => "ENOSPC",
            io::ErrorKind::PermissionDenied => "EACCES",
            _ if matches!(e.raw_os_error(), Some(32 | 33)) => "EBUSY",
            _ => "EIO",
        };
        Self::new(code, e.to_string())
    }
}
type Result<T> = std::result::Result<T, Failure>;
#[derive(Default)]
pub struct Progress {
    loaded: AtomicU64,
    connections: AtomicU32,
}
impl Progress {
    pub fn snapshot(&self) -> (u64, u32) {
        (
            self.loaded.load(Ordering::Acquire),
            self.connections.load(Ordering::Acquire),
        )
    }
}
struct Connection<'a>(&'a Progress);
impl Drop for Connection<'_> {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::AcqRel);
    }
}

pub struct Asset {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub cache_root: PathBuf,
    pub destination: PathBuf,
}
struct Download {
    spec: Asset,
    client: Client,
    progress: Arc<Progress>,
    endpoint: Mutex<Option<Url>>,
    cooldown: Mutex<(Instant, u64)>,
}
struct Stage {
    path: PathBuf,
    owned: bool,
}
impl Stage {
    fn open(&mut self) -> io::Result<File> {
        let f = File::options()
            .create_new(true)
            .write(true)
            .open(&self.path)?;
        self.owned = true;
        Ok(f)
    }
    fn discard(&mut self) -> io::Result<()> {
        if self.owned {
            match fs::remove_file(&self.path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                other => other?,
            }
            self.owned = false;
        }
        Ok(())
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = self.discard();
    }
}

#[derive(Clone)]
struct Part {
    start: u64,
    end: u64,
    saved: u64,
    path: PathBuf,
}
impl Part {
    fn complete(&self) -> bool {
        self.start + self.saved == self.end + 1
    }
    fn append(&self) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        let f = File::options()
            .create(true)
            .append(true)
            .share_mode(1)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)?;
        let m = f.metadata()?;
        if !m.is_file()
            || storage::is_redirect(&m)
            || m.len() != self.saved
            || storage::replace::linked(&self.path)?
        {
            return Err(io::Error::other("下载分段已变化"));
        }
        Ok(f)
    }
}
fn ranges(dir: &Path, size: u64) -> Result<Vec<Part>> {
    let mut parts = Vec::new();
    let mut start = 0;
    while start < size {
        let end = (start + if start == 0 { MIB } else { 2 * MIB }).min(size) - 1;
        let path = storage::checked_child(dir, &format!("{start}-{end}.part"))?;
        let saved = match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
            Ok(m) if !m.is_file() || storage::is_redirect(&m) => {
                return Err(Failure::new("EIO", "无效的下载分段"));
            }
            Ok(m) if m.len() > end - start + 1 || storage::replace::linked(&path)? => {
                fs::remove_file(&path)?;
                0
            }
            Ok(m) => m.len(),
        };
        parts.push(Part {
            start,
            end,
            path,
            saved,
        });
        start = end + 1;
    }
    Ok(parts)
}
fn retry_after(s: &str) -> Option<u64> {
    let s = s.trim();
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return Some(
            s.parse::<u64>()
                .unwrap_or(u64::MAX)
                .saturating_mul(1000)
                .min(9_007_199_254_740_991),
        );
    }
    let at = httpdate::parse_http_date(s).ok()?;
    Some(
        at.duration_since(SystemTime::now())
            .unwrap_or_default()
            .as_millis() as u64,
    )
}
fn trusted_endpoint(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("release-assets.githubusercontent.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}
impl Asset {
    pub async fn receive(
        self,
        progress: Arc<Progress>,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<()> {
        if self.size == 0
            || self.size > 512 * MIB
            || self.sha256.len() != 64
            || !self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Failure::new(
                "invalidAsset",
                "组件下载大小或 SHA-256 无效。",
            ));
        }
        if !Url::parse(&self.url).is_ok_and(|u| {
            (u.scheme() == "https"
                || (cfg!(test) && u.host_str() == Some("127.0.0.1") && u.scheme() == "http"))
                && u.username().is_empty()
                && u.password().is_none()
        }) {
            return Err(Failure::new("invalidAsset", "无效的组件下载地址"));
        }
        storage::verify_parents(
            self.destination
                .parent()
                .ok_or_else(|| io::Error::other("无效的下载目录"))?,
        )?;
        let builder = Client::builder();
        #[cfg(test)]
        let builder = builder.no_proxy();
        let client = builder
            .user_agent("NeuralFrame")
            .connect_timeout(IDLE)
            .read_timeout(IDLE)
            .https_only(!cfg!(test))
            .build()
            .map_err(Failure::network)?;
        let download = Arc::new(Download {
            spec: self,
            client,
            progress,
            endpoint: Mutex::new(None),
            cooldown: Mutex::new((Instant::now(), 10_000)),
        });
        let cancelled = || Failure::new("aborted", "已取消下载。");
        if *cancel.borrow() {
            return Err(cancelled());
        }
        tokio::select! {
            biased;
            _=cancel.changed()=>Err(cancelled()),
            result=download.run()=>result
        }
    }
}

impl Download {
    async fn cooldown(&self, minimum: u64) {
        let floor = Instant::now() + Duration::from_millis(minimum);
        loop {
            let at = self.cooldown.lock().unwrap().0.max(floor);
            if at <= Instant::now() {
                return;
            }
            sleep_until(at).await;
        }
    }
    fn reserve(&self, ms: u64) -> bool {
        if ms > 10_000 {
            return false;
        }
        let now = Instant::now();
        let at = now + Duration::from_millis(ms);
        let mut current = self.cooldown.lock().unwrap();
        let extra = at.saturating_duration_since(current.0.max(now)).as_millis() as u64;
        if extra > current.1 {
            return false;
        }
        current.1 -= extra;
        current.0 = current.0.max(at);
        true
    }
    async fn transfer(
        &self,
        mut part: Option<&mut Part>,
        mut stage: Option<&mut Stage>,
    ) -> Result<bool> {
        for attempt in 0..=2u64 {
            self.cooldown(0).await;
            let mut err = match self
                .once(part.as_deref_mut(), stage.as_deref_mut(), attempt == 0)
                .await
            {
                Ok(full) => return Ok(full),
                Err(e) => e,
            };
            if err.code != "interrupted" {
                return Err(err);
            }
            let throttled = matches!(err.status, Some(429 | 503));
            let delay = err.retry_after_ms.unwrap_or(500 * (attempt + 1));
            if throttled && !self.reserve(delay) {
                err.code = "retryAfterExceeded";
                err.retry_after_ms = Some(delay);
                return Err(err);
            }
            if attempt == 2 {
                return Err(err);
            }
            if part.as_ref().is_some_and(|p| p.complete()) {
                return Ok(false);
            }
            if let Some(s) = stage.as_mut() {
                s.discard()?;
            }
            if !throttled {
                self.cooldown(delay).await;
            }
        }
        unreachable!()
    }
    async fn once(
        &self,
        mut part: Option<&mut Part>,
        stage: Option<&mut Stage>,
        reuse: bool,
    ) -> Result<bool> {
        let endpoint = if reuse && stage.is_none() {
            self.endpoint.lock().unwrap().clone()
        } else {
            None
        };
        let mut request = self
            .client
            .get(endpoint.as_ref().map(Url::as_str).unwrap_or(&self.spec.url));
        if let Some(p) = part.as_ref() {
            request = request.header(
                header::RANGE,
                format!("bytes={}-{}", p.start + p.saved, p.end),
            );
        }
        self.progress.connections.fetch_add(1, Ordering::AcqRel);
        let _connection = Connection(&self.progress);
        let mut res = request.send().await.map_err(Failure::network)?;
        let status = res.status();
        if part.is_some()
            && (status == StatusCode::RANGE_NOT_SATISFIABLE
                || (status == StatusCode::OK && stage.is_none()))
        {
            return Err(Failure::new("range", "分段请求不受支持"));
        }
        if endpoint.is_some() && status == StatusCode::FORBIDDEN {
            self.endpoint.lock().unwrap().take();
            return Err(Failure::new("interrupted", "下载链接已过期。"));
        }
        let partial = part.is_some() && status == StatusCode::PARTIAL_CONTENT;
        if !partial && status != StatusCode::OK {
            let code = status.as_u16();
            let retry = if matches!(code, 429 | 503) {
                res.headers()
                    .get(header::RETRY_AFTER)
                    .and_then(|v| retry_after(v.to_str().ok()?))
            } else {
                None
            };
            let hint = retry
                .filter(|n| *n > 0)
                .map(|n| format!("，请在 {} 秒后重试。", n.div_ceil(1000)))
                .unwrap_or_default();
            return Err(Failure {
                code: if code >= 500 || matches!(code, 408 | 429) {
                    "interrupted"
                } else {
                    "http"
                },
                status: Some(code),
                retry_after_ms: retry,
                message: format!("下载服务返回 HTTP {code}{hint}"),
            });
        }
        let (mut file, mut left) = if partial {
            let p = part.as_ref().unwrap();
            let start = p.start + p.saved;
            let expected = format!("bytes {start}-{}/{}", p.end, self.spec.size);
            if !res
                .headers()
                .get(header::CONTENT_RANGE)
                .is_some_and(|h| h.as_bytes().eq_ignore_ascii_case(expected.as_bytes()))
            {
                return Err(Failure::new(
                    "invalidRange",
                    "服务器返回的下载分段与请求不符。",
                ));
            }
            if trusted_endpoint(res.url()) {
                *self.endpoint.lock().unwrap() = Some(res.url().clone());
            }
            (p.append()?, p.end - start + 1)
        } else {
            self.progress.loaded.store(0, Ordering::Release);
            (stage.unwrap().open()?, self.spec.size)
        };
        while let Some(chunk) = res.chunk().await.map_err(Failure::network)? {
            let len = chunk.len() as u64;
            left = left
                .checked_sub(len)
                .ok_or_else(|| Failure::new("invalidSize", "下载文件大小超出清单。"))?;
            file.write_all(&chunk)?;
            if partial {
                part.as_mut().unwrap().saved += len
            }
            self.progress.loaded.fetch_add(len, Ordering::AcqRel);
        }
        if left != 0 {
            return Err(Failure::new("interrupted", INCOMPLETE));
        }
        Ok(!partial)
    }
    async fn parallel(self: &Arc<Self>, parts: &[Part]) -> Result<()> {
        let mut group = JoinSet::new();
        let mut missing = parts.iter().filter(|p| !p.complete());
        loop {
            while group.len() < 4 {
                let Some(mut part) = missing.next().cloned() else {
                    break;
                };
                let this = self.clone();
                group.spawn(async move { this.transfer(Some(&mut part), None).await });
            }
            match group.join_next().await {
                None => return Ok(()),
                Some(Ok(Ok(_))) => (),
                Some(Ok(Err(err))) => {
                    group.shutdown().await;
                    return Err(err);
                }
                Some(Err(err)) => return Err(Failure::new("EIO", err.to_string())),
            }
        }
    }
    async fn run(self: &Arc<Self>) -> Result<()> {
        for round in 0..=1 {
            let mut stage = Stage {
                path: self.spec.destination.clone(),
                owned: false,
            };
            let mut reused = false;
            let mut directory = None;
            if self.spec.size < 8 * MIB {
                self.transfer(None, Some(&mut stage)).await?;
            } else {
                let dir = storage::checked_child(
                    &self.spec.cache_root,
                    &format!("partial-downloads/{}", self.spec.sha256),
                )?;
                storage::verify_parents(&dir)?;
                fs::create_dir_all(&dir)?;
                let mut parts = ranges(&dir, self.spec.size)?;
                let loaded = parts.iter().map(|p| p.saved).sum::<u64>();
                self.progress.loaded.store(loaded, Ordering::Release);
                let result = async {
                    if !parts[0].complete()
                        && self.transfer(Some(&mut parts[0]), Some(&mut stage)).await?
                    {
                        return Ok(true);
                    }
                    self.parallel(&parts[1..]).await?;
                    Ok::<bool, Failure>(false)
                }
                .await;
                match result {
                    Err(e) if e.code == "range" => {
                        stage.discard()?;
                        self.transfer(None, Some(&mut stage)).await?;
                    }
                    Err(e) => return Err(e),
                    Ok(true) => (),
                    Ok(false) => {
                        reused = loaded > 0;
                        let mut out = stage.open()?;
                        for p in &parts {
                            use std::os::windows::fs::OpenOptionsExt;
                            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
                            storage::verify_parents(&dir)?;
                            let source = File::options()
                                .read(true)
                                .share_mode(1)
                                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                                .open(&p.path)?;
                            let meta = source.metadata()?;
                            let expected = p.end - p.start + 1;
                            if !meta.is_file()
                                || storage::is_redirect(&meta)
                                || meta.len() != expected
                                || storage::replace::linked(&p.path)?
                            {
                                return Err(Failure::new("EIO", INCOMPLETE));
                            }
                            let n = io::copy(&mut source.take(expected), &mut out)?;
                            if n != p.end - p.start + 1 {
                                return Err(Failure::new("EIO", INCOMPLETE));
                            }
                            tokio::task::yield_now().await;
                        }
                    }
                }
                directory = Some((dir, parts));
            }
            let verified = storage::sha256(&stage.path)? == self.spec.sha256;
            if let Some((dir, parts)) = directory {
                // The cache may contain concurrent diagnostics or a future range format.
                // Remove only this transfer's exact part names.
                storage::verify_parents(&dir)?;
                for p in parts {
                    match fs::remove_file(p.path) {
                        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                        _ => (),
                    }
                }
                if let Err(e) = fs::remove_dir(dir)
                    && !matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                    )
                {
                    return Err(e.into());
                }
            }
            if verified {
                stage.owned = false;
                return Ok(());
            }
            if round == 1 || !reused {
                return Err(Failure::new("componentChecksum", MISMATCH));
            }
            self.endpoint.lock().unwrap().take();
        }
        unreachable!()
    }
}
