//! Small bounded metadata requests. A credential can only be attached to an
//! API request and is never carried across a redirect or into the asset client.
use super::*;
use crate::download::Transfer;
use reqwest::{Client, header, redirect::Policy};
use std::{collections::HashMap, time::Duration};

pub const INTERVAL: i64 = 300_000;
pub const TOO_LARGE: &str = "组件响应内容超过限制";
const AGENT: &str = "NeuralFrame-Component-Library";
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Kind {
    Api,
    Verify,
    Feed,
    Page,
    Head,
    // The latest-release endpoint must report its first redirect verbatim.
    Latest,
    ReleaseApi,
}
pub struct Request {
    pub url: String,
    pub kind: Kind,
    pub etag: Option<String>,
    pub limit: usize,
}
impl Request {
    pub fn new(kind: Kind, url: impl Into<String>, limit: usize) -> Self {
        Self {
            url: url.into(),
            kind,
            limit,
            etag: None,
        }
    }
    pub fn conditional(mut self, etag: &Value) -> Self {
        self.etag = etag.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        self
    }
}
pub struct Reply {
    pub url: String,
    pub code: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}
impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.code)
    }
    pub fn header(&self, k: &str) -> &str {
        self.headers.get(k).map_or("", String::as_str)
    }
    pub fn number(&self, k: &str) -> Option<i64> {
        let s = self.header(k);
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<i64>().ok().filter(|v| *v <= 9007199254740991)
    }
    pub fn quota(&self) -> Option<Value> {
        let limit = self.number("x-ratelimit-limit")?;
        let remaining = self.number("x-ratelimit-remaining")?;
        let reset = self.number("x-ratelimit-reset")?.checked_mul(1000)?;
        (limit > 0 && remaining <= limit && reset <= 9007199254740991)
            .then(|| json!({"limit":limit,"remaining":remaining,"resetAt":reset}))
    }
    pub fn retry(&self, now: i64) -> i64 {
        let retry = self.header("retry-after");
        let exhausted = self.header("x-ratelimit-remaining") == "0";
        if !(exhausted || self.code == 429 || (self.code == 403 && !retry.is_empty())) {
            return 0;
        }
        let reset = if exhausted {
            self.number("x-ratelimit-reset")
                .unwrap_or_default()
                .saturating_mul(1000)
        } else {
            0
        };
        let retry = self
            .number("retry-after")
            .map(|n| now.saturating_add(n.saturating_mul(1000)))
            .or_else(|| {
                httpdate::parse_http_date(retry)
                    .ok()
                    .map(|d| DateTime::<Utc>::from(d).timestamp_millis())
            })
            .unwrap_or(0);
        (now + INTERVAL).max(reset).max(retry)
    }
}

pub trait Http: Sync {
    fn send(&self, req: Request, token: Option<&str>, tx: &Transfer) -> Result<Reply>;
}

pub struct Network {
    direct: Client,
    public: Client,
    runtime: tokio::runtime::Runtime,
}
fn trusted_api(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("api.github.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && (url.path().starts_with("/repos/") || url.path() == "/rate_limit")
}
fn public_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}
impl Network {
    pub fn new() -> Result<Self> {
        let client = || {
            Client::builder()
                .https_only(true)
                .user_agent(AGENT)
                .connect_timeout(Duration::from_secs(12))
        };
        let direct = client().redirect(Policy::none()).build()?;
        let public = client()
            .redirect(Policy::custom(|attempt| {
                if attempt.previous().len() < 6 && public_host(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .build()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        Ok(Self {
            direct,
            public,
            runtime,
        })
    }
    async fn read(&self, req: Request, token: Option<&str>) -> Result<Reply> {
        let url = Url::parse(&req.url)?;
        let api = matches!(req.kind, Kind::Api | Kind::Verify | Kind::ReleaseApi);
        ensure!(
            if api {
                trusted_api(&url)
            } else if req.kind == Kind::Feed {
                url.scheme() == "https"
                    && url.host_str() == Some("raw.githubusercontent.com")
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.port().is_none()
            } else {
                public_host(&url)
            },
            "无效的版本地址"
        );
        let client = if api || matches!(req.kind, Kind::Feed | Kind::Latest) {
            &self.direct
        } else {
            &self.public
        };
        let mut r = if matches!(req.kind, Kind::Head | Kind::Latest) {
            client.head(url).header(header::ACCEPT_ENCODING, "identity")
        } else {
            client.get(url)
        };
        if api {
            r = r.header(header::ACCEPT, "application/vnd.github+json");
            if let Some(token) = token {
                let mut secret = header::HeaderValue::from_str(&format!("Bearer {token}"))?;
                secret.set_sensitive(true);
                r = r
                    .header(header::AUTHORIZATION, secret)
                    .header(header::CACHE_CONTROL, "no-store");
            }
        } else if req.kind == Kind::Feed {
            r = r
                .header(header::ACCEPT, "application/json")
                .header(header::CACHE_CONTROL, "no-store")
        }
        if let Some(etag) = req.etag {
            r = r.header(header::IF_NONE_MATCH, etag);
        }
        let seconds = match req.kind {
            Kind::ReleaseApi => 8,
            Kind::Api => 30,
            Kind::Feed => 20,
            _ => 12,
        };
        let network = |_: reqwest::Error| {
            anyhow!(if api {
                "GitHub API 连接失败"
            } else {
                "无法连接更新服务"
            })
        };
        let mut r = r
            .timeout(Duration::from_secs(seconds))
            .send()
            .await
            .map_err(network)?;
        let code = r.status().as_u16();
        let mut headers = HashMap::new();
        for key in [
            "x-ratelimit-limit",
            "x-ratelimit-remaining",
            "x-ratelimit-reset",
            "retry-after",
            "etag",
            "link",
            "content-length",
            "location",
        ] {
            if let Some(v) = r.headers().get(key).and_then(|v| v.to_str().ok()) {
                headers.insert(key.to_owned(), v.to_owned());
            }
        }
        let limit = if code == 403 && req.kind == Kind::Api {
            64 * 1024
        } else if r.status().is_success() {
            req.limit
        } else {
            0
        };
        let mut body = vec![];
        if limit > 0 {
            ensure!(
                r.content_length().is_none_or(|n| n <= limit as u64),
                TOO_LARGE
            );
            while let Some(chunk) = r.chunk().await.map_err(network)? {
                ensure!(body.len() + chunk.len() <= limit, TOO_LARGE);
                body.extend_from_slice(&chunk);
            }
        }
        Ok(Reply {
            url: r.url().to_string(),
            headers,
            code,
            body,
        })
    }
}
impl Http for Network {
    fn send(&self, req: Request, token: Option<&str>, tx: &Transfer) -> Result<Reply> {
        let mut cancel = tx.receiver();
        tx.check()?;
        self.runtime.block_on(async {
            tokio::select! {
                reply=self.read(req,token)=>reply,
                _=cancel.changed()=>bail!("已取消检查，保留上次结果。"),
            }
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_scope_and_backoff() {
        for (u, valid) in [
            ("https://api.github.com/rate_limit", true),
            ("https://api.github.com/repos/test/x", true),
            ("https://github.com/repos/test/x", false),
            ("https://user@api.github.com/repos/x", false),
            ("https://api.github.com:444/repos/x", false),
            ("http://api.github.com/repos/x", false),
            ("https://api.github.com/user", false),
        ] {
            assert_eq!(trusted_api(&Url::parse(u).unwrap()), valid)
        }
        let mut response = Reply {
            url: String::new(),
            code: 403,
            headers: HashMap::from([
                ("x-ratelimit-limit".to_owned(), "60".to_owned()),
                ("x-ratelimit-remaining".into(), "0".into()),
                ("x-ratelimit-reset".into(), "800".into()),
            ]),
            body: vec![],
        };
        assert_eq!(response.quota().unwrap()["resetAt"], 800000);
        assert_eq!(response.retry(42000), 800000);
        response.headers.insert("retry-after".into(), "900".into());
        assert_eq!(response.retry(42000), 942000);
        response
            .headers
            .insert("x-ratelimit-remaining".into(), "61".into());
        assert!(response.quota().is_none());
    }
}
