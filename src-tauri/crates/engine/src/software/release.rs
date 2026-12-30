use crate::{
    components::{
        digest_id,
        updates::http::{Http, Kind, Request},
    },
    download::Transfer,
};
use anyhow::{Result, anyhow, ensure};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edition {
    Setup,
    Portable,
}
impl Edition {
    pub fn platform(self) -> &'static str {
        match self {
            Self::Setup => "windows-setup",
            Self::Portable => "windows-portable",
        }
    }
    pub(super) fn filename(self, number: &str) -> String {
        let kind = match self {
            Self::Setup => "Setup",
            Self::Portable => "Portable",
        };
        // 1.1.0 is the last bridge release for the original Rust updater.
        // Neither format matches the Electron 0.x version-kind-arch names.
        if version(number).is_some_and(|v| v <= [1, 1, 0]) {
            format!("NeuralFrame-{number}-Native-{kind}-x64.exe")
        } else {
            format!("NeuralFrame-{number}-x64-{kind}.exe")
        }
    }
}

#[derive(Clone, Debug)]
pub struct Release {
    pub(super) name: String,
    pub(super) url: String,
    pub(super) size: u64,
    pub(super) sha256: String,
}
impl Release {
    pub fn total(&self) -> u64 {
        self.size
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

pub struct Catalog {
    pub answer: Value,
    pub release: Option<Release>,
}
impl Catalog {
    pub fn empty(current: &str, edition: Edition) -> Self {
        Self {
            answer: json!({"current":current,"latest":null,"newer":false,"platform":edition.platform()}),
            release: None,
        }
    }
}

fn version(s: &str) -> Option<[u64; 3]> {
    let mut parts = s.strip_prefix('v').unwrap_or(s).split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let part = parts.next()?;
        if part.is_empty() || part.len() > 16 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

fn valid_repo(repo: &str) -> bool {
    let valid = |s: &str| {
        !matches!(s, "" | "." | "..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    };
    repo.split_once('/')
        .is_some_and(|(owner, project)| valid(owner) && valid(project))
}

fn latest(http: &impl Http, repo: &str, tx: &Transfer, retry: &mut i64) -> Result<(Value, bool)> {
    ensure!(valid_repo(repo), "软件发布仓库无效");
    let now = Utc::now().timestamp_millis();
    if now >= *retry {
        let reply = http.send(
            Request::new(
                Kind::ReleaseApi,
                format!("https://api.github.com/repos/{repo}/releases/latest"),
                2 * 1024 * 1024,
            ),
            None,
            tx,
        )?;
        if reply.ok() {
            return Ok((serde_json::from_slice(&reply.body)?, false));
        }
        ensure!(
            matches!(reply.code, 403 | 429) && reply.header("x-ratelimit-remaining") == "0",
            "无法读取软件版本"
        );
        let reset = reply
            .number("x-ratelimit-reset")
            .unwrap_or_default()
            .saturating_mul(1000);
        let after = reply
            .number("retry-after")
            .map(|n| now.saturating_add(n.saturating_mul(1000)))
            .or_else(|| {
                httpdate::parse_http_date(reply.header("retry-after"))
                    .ok()
                    .map(|t| DateTime::<Utc>::from(t).timestamp_millis())
            })
            .unwrap_or_default();
        *retry = reset.max(after);
        if *retry <= now {
            *retry = now + 60_000
        }
    }
    let root = format!("https://github.com/{repo}/releases");
    let reply = http.send(
        Request::new(Kind::Latest, format!("{root}/latest"), 0),
        None,
        tx,
    )?;
    let tag = reply
        .header("location")
        .strip_prefix(&format!("{root}/tag/"))
        .unwrap_or_default();
    ensure!(
        matches!(reply.code, 301 | 302 | 303 | 307 | 308) && version(tag).is_some(),
        "无法确认最新正式版。"
    );
    Ok((json!({"tag_name":tag}), true))
}

struct Source<'a, H> {
    http: &'a H,
    tx: &'a Transfer,
    url: String,
    release: &'a Value,
    from_page: bool,
}
impl<H: Http> Source<'_, H> {
    fn asset(&self, name: &str, max: u64) -> Result<(String, u64, Option<String>)> {
        let url = format!("{}/{name}", self.url);
        let (size, digest) = if self.from_page {
            let reply = self
                .http
                .send(Request::new(Kind::Head, &url, 0), None, self.tx)?;
            ensure!(reply.code == 200, "无法核对正式版文件大小。");
            (reply.number("content-length").unwrap_or(0) as u64, None)
        } else {
            let mut assets = self.release["assets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["name"] == name);
            let file = assets
                .next()
                .filter(|a| a["browser_download_url"] == url && assets.next().is_none())
                .ok_or_else(|| anyhow!("发布中缺少匹配的文件：{name}"))?;
            let hash = &file["digest"];
            ensure!(
                hash.is_null() || hash.is_string(),
                "更新文件的 SHA-256 无效"
            );
            (
                file["size"].as_u64().unwrap_or_default(),
                hash.as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_ascii_lowercase),
            )
        };
        ensure!((1..=max).contains(&size), "更新文件大小无效");
        Ok((url, size, digest))
    }
    fn checksum(&self, name: &str) -> Result<String> {
        let (url, length, _) = self.asset("SHA256SUMS.txt", 65536)?;
        let reply = self.http.send(
            Request::new(Kind::Page, url, length as usize),
            None,
            self.tx,
        )?;
        ensure!(
            reply.ok() && reply.body.len() as u64 == length,
            "无法读取发布校验清单"
        );
        let mut matches = std::str::from_utf8(&reply.body)?
            .lines()
            .filter_map(|line| {
                let mut words = line.split_whitespace();
                let hash = words.next()?.to_ascii_lowercase();
                let target = words.next()?;
                (words.next().is_none()
                    && target.strip_prefix('*').unwrap_or(target) == name
                    && digest_id(&hash))
                .then_some(hash)
            });
        matches
            .next()
            .filter(|_| matches.next().is_none())
            .ok_or_else(|| anyhow!("更新文件缺少有效的 SHA-256 校验值"))
    }
    fn resolve(&self, name: String) -> Result<Release> {
        let (url, size, digest) = self.asset(&name, 512 * 1024 * 1024)?;
        let sha256 = if let Some(value) = digest {
            value
                .strip_prefix("sha256:")
                .filter(|s| digest_id(s))
                .ok_or_else(|| anyhow!("更新文件的 SHA-256 无效"))?
                .to_owned()
        } else {
            self.checksum(&name)?
        };
        Ok(Release {
            name,
            url,
            size,
            sha256,
        })
    }
}

pub fn lookup(
    current: &str,
    repo: &str,
    edition: Edition,
    http: &impl Http,
    tx: &Transfer,
    retry: &mut i64,
) -> Catalog {
    let mut catalog = Catalog::empty(current, edition);
    let Ok((release, from_page)) = latest(http, repo, tx, retry) else {
        return catalog;
    };
    let tag = release["tag_name"].as_str().unwrap_or("");
    let (Some(remote), Some(local)) = (version(tag), version(current)) else {
        return catalog;
    };
    if release["draft"] == true || release["prerelease"] == true {
        return catalog;
    }
    let number = tag.strip_prefix('v').unwrap_or(tag);
    let answer = &mut catalog.answer;
    answer["latest"] = json!(number);
    answer["newer"] = json!(remote > local);
    for (key, field) in [
        ("body", "notes"),
        ("name", "title"),
        ("published_at", "publishedAt"),
    ] {
        if let Some(t) = release[key]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            answer[field] = json!(t)
        }
    }
    if remote > local {
        let source = Source {
            http,
            tx,
            url: format!("https://github.com/{repo}/releases/download/{tag}"),
            release: &release,
            from_page,
        };
        match source.resolve(edition.filename(number)) {
            Ok(file) => {
                answer["canInstall"] = json!(true);
                answer["assetName"] = json!(file.name);
                answer["size"] = json!(file.size);
                catalog.release = Some(file)
            }
            Err(e) => {
                answer["canInstall"] = json!(false);
                answer["updateMessage"] = json!(e.to_string())
            }
        }
    }
    catalog
}
