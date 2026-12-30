//! Public store search and image sources. Fast requests for a known app ID
//! bypass the rate-limited metadata queue entirely.
use super::{id, mime};
use icu_normalizer::ComposingNormalizer;
use regex::Regex;
use reqwest::{Client, Url, redirect};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    sync::{Arc, LazyLock, Mutex, OnceLock, Weak},
    time::Duration,
};
use tokio::{sync::OnceCell, time::Instant};

const MAX_BYTES: usize = 16 * 1024 * 1024;
static SOURCES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../../src/core/steam-artwork.json"))
        .expect("built-in artwork sources")
});

pub(super) fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn some<'a>(v: &'a Value, fallback: &'a Value) -> &'a Value {
    if v.is_null() || v == "" || v == 0 || v == false {
        fallback
    } else {
        v
    }
}

pub fn clean_name(name: &str) -> String {
    static GROUPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\([^)]*\)").unwrap());
    static LABELS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i-u)\b(?:repack|fitgirl|dodi|elamigos|codex|rune|empress|plaza|skidrow|multi\d*)\b",
        )
        .unwrap()
    });
    let groups = GROUPS.replace_all(name, " ");
    let cleaned = LABELS.replace_all(&groups, " ");
    cleaned
        .split(|c: char| c.is_whitespace() || matches!(c, '_' | '-' | '–' | '—' | ':' | '\u{feff}'))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize(s: &str) -> String {
    static PUNCTUATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}]+").unwrap());
    let lower = ComposingNormalizer::new_nfkc().normalize(s).to_lowercase();
    PUNCTUATION.replace_all(&lower, " ").trim().to_owned()
}

fn known(name: &str) -> &'static Value {
    static ALIASES: LazyLock<HashMap<String, &'static Value>> = LazyLock::new(|| {
        let mut aliases = HashMap::new();
        for game in rows(&SOURCES["known"]) {
            for alias in rows(&game["aliases"]) {
                aliases.insert(normalize(&clean_name(text(alias))), game);
            }
        }
        aliases
    });
    ALIASES
        .get(&normalize(&clean_name(name)))
        .copied()
        .unwrap_or(&Value::Null)
}
fn asset(id: &str, name: &str) -> String {
    format!("https://shared.cloudflare.steamstatic.com/store_item_assets/steam/apps/{id}/{name}")
}

pub fn tile_urls(name: &str, appid: &Value) -> Vec<String> {
    let known = if id(appid).is_empty() {
        known(name)
    } else {
        &Value::Null
    };
    let app = id(some(appid, &known["appid"]));
    let banner = if known["name"] == "Honkai: Star Rail" {
        &SOURCES["starRailBanner"]
    } else {
        &SOURCES["banners"][&app]
    };
    let mut urls = Vec::new();
    if let Some(banner) = banner.as_str() {
        urls.push(format!(
            "https://img.nvidiagrid.net/apps/{banner};f=webp;q=85;w=960"
        ));
    }
    if !app.is_empty() && app.bytes().all(|b| b.is_ascii_digit()) {
        urls.push(asset(&app, "capsule_616x353.jpg"));
        if app == "292030" {
            urls.push(asset(&app, "header.jpg"))
        }
    }
    urls
}

pub fn pick<'a>(items: &'a [Value], query: &str) -> Option<&'a Value> {
    let query = normalize(query);
    if query.is_empty() {
        return None;
    }
    let terms = query.split(' ').collect::<HashSet<_>>();
    let mut best = None;
    let mut threshold = 10.0;
    for row in items {
        if !matches!(text(&row["type"]), "" | "app") {
            continue;
        }
        let name = normalize(text(&row["name"]));
        if name.is_empty() {
            continue;
        }
        let words = name.split(' ').collect::<Vec<_>>();
        let common = words.iter().filter(|word| terms.contains(**word)).count();
        let mut score = if name == query {
            120.0
        } else if name.starts_with(&query) || query.starts_with(&name) {
            70.0
        } else {
            0.0
        };
        score += common as f64 / terms.len() as f64 * 40.0;
        score -= words.len().saturating_sub(terms.len()) as f64 * 6.0;
        if score > threshold {
            threshold = score;
            best = Some(row);
        }
    }
    best
}

type Lookup = Result<Value, String>;
type Flight = OnceCell<Lookup>;
#[derive(Default)]
pub(super) struct Flights(Mutex<HashMap<String, Weak<Flight>>>);
impl Flights {
    pub(super) async fn share(&self, key: String, work: impl AsyncFnOnce() -> Lookup) -> Lookup {
        let request = {
            let mut pending = self.0.lock().unwrap_or_else(|e| e.into_inner());
            pending.retain(|_, request| request.strong_count() != 0);
            let entry = pending.entry(key.clone()).or_default();
            entry.upgrade().unwrap_or_else(|| {
                let request = Arc::new(Flight::new());
                *entry = Arc::downgrade(&request);
                request
            })
        };
        let result = request.get_or_init(|| work()).await.clone();
        let mut pending = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if pending
            .get(&key)
            .is_some_and(|job| job.ptr_eq(&Arc::downgrade(&request)))
        {
            pending.remove(&key);
        }
        result
    }
}

pub trait Transport: Sync {
    fn get(&self, url: &str, image: bool) -> impl Future<Output = Result<Vec<u8>, String>> + Send;
}

#[derive(Default)]
pub struct Http(OnceLock<Client>);
fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.host_str().is_some_and(|host| {
            matches!(
                host,
                "store.steampowered.com" | "img.nvidiagrid.net" | "cdn1.epicgames.com"
            ) || [
                "steamstatic.com",
                "steamusercontent.com",
                "steamcommunity.com",
            ]
            .iter()
            .any(|domain| {
                host == *domain
                    || host
                        .strip_suffix(domain)
                        .is_some_and(|part| part.ends_with('.'))
            })
        })
}

impl Transport for Http {
    async fn get(&self, url: &str, image: bool) -> Result<Vec<u8>, String> {
        let parsed = Url::parse(url).map_err(|_| "artwork URL unavailable")?;
        if !allowed(&parsed) {
            return Err("artwork URL unavailable".to_owned());
        }
        if self.0.get().is_none() {
            let client = Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(redirect::Policy::custom(|request| {
                    if request.previous().len() < 10 && allowed(request.url()) {
                        request.follow()
                    } else {
                        request.stop()
                    }
                }))
                .build()
                .map_err(|e| e.to_string())?;
            let _ = self.0.set(client);
        }
        let mut request = self.0.get().expect("client initialized").get(parsed);
        if !image {
            request = request.header("Accept-Language", "en")
        }
        let mut response = request
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            return Err(if image {
                format!("download failed ({status})")
            } else {
                format!("Steam replied {status}")
            });
        }
        if response
            .content_length()
            .is_some_and(|size| size > MAX_BYTES as u64)
        {
            return Err("artwork too large".into());
        }
        let mut data = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| e.without_url().to_string())?
        {
            if data.len() + chunk.len() > MAX_BYTES {
                return Err("artwork too large".into());
            }
            data.extend_from_slice(&chunk);
        }
        Ok(data)
    }
}

fn term(query: &str) -> String {
    let mut encoded = String::new();
    for byte in query.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(byte as char)
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

pub struct Steam<T = Http> {
    transport: T,
    slot: tokio::sync::Mutex<Option<Instant>>,
    lookups: Flights,
}

impl Default for Steam<Http> {
    fn default() -> Self {
        Self::new(Http::default())
    }
}

impl<T: Transport> Steam<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            slot: tokio::sync::Mutex::new(None),
            lookups: Flights::default(),
        }
    }
    async fn json(&self, url: &str) -> Lookup {
        // Serialize start slots only. A slow request never holds up the next.
        {
            let mut previous = self.slot.lock().await;
            if let Some(then) = *previous {
                tokio::time::sleep_until(then + Duration::from_millis(320)).await;
            }
            *previous = Some(Instant::now());
        }
        let bytes = self.transport.get(url, false).await?;
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())
    }
    async fn search(&self, name: &str) -> Lookup {
        let query = clean_name(name);
        if query.is_empty() {
            return Ok(Value::Null);
        }
        self.lookups
            .share(format!("search:{}", normalize(&query)), async || {
                let url = format!(
                    "https://store.steampowered.com/api/storesearch/?term={}&cc=us&l=en",
                    term(&query)
                );
                let result = self.json(&url).await?;
                Ok(pick(rows(&result["items"]), &query)
                    .cloned()
                    .unwrap_or_default())
            })
            .await
    }
    async fn details(&self, app: &str) -> Value {
        self.lookups.share(format!("details:{app}"),async ||{
            static YEAR:LazyLock<Regex>=LazyLock::new(||Regex::new("[0-9]{4}").unwrap());
            let url=format!("https://store.steampowered.com/api/appdetails?appids={app}&cc=us&l=english");
            let response=self.json(&url).await?;
            let record=&response[app];
            let data=&record["data"];
            if record["success"]!=true||!data.is_object(){return Ok(Value::Null)}
            let year=YEAR.find(text(&data["release_date"]["date"])).and_then(|v|v.as_str().parse::<u32>().ok());
            let genres=rows(&data["genres"]).iter().take(3).map(|g|&g["description"]).collect::<Vec<_>>();
            Ok(json!({"name":some(&data["name"],&Value::Null),"headerUrl":some(&data["header_image"],&Value::Null),
                "summary":some(&data["short_description"],&Value::Null),"released":year,
                "rating":some(&data["metacritic"]["score"],&Value::Null),"genres":genres}))
        }).await.unwrap_or_default()
    }
    pub async fn look(&self, name: &str, appid: &Value, details: bool) -> Lookup {
        let known = if id(appid).is_empty() {
            known(name)
        } else {
            &Value::Null
        };
        if known["heroUrl"].is_string() {
            return Ok(
                json!({"name":known["name"],"source":known["source"],"appid":null,
                "coverUrl":null,"heroUrl":known["heroUrl"],"heroFallbackUrl":null,"genres":[]}),
            );
        }
        let mut selected = some(appid, &known["appid"]).clone();
        let mut label = json!(name);
        if id(&selected).is_empty() {
            let found = self.search(name).await?;
            selected = found["id"].clone();
            label = some(&found["name"], &label).clone();
        }
        let app = id(&selected);
        if app.is_empty() || !app.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(Value::Null);
        }
        let info = if details {
            self.details(&app).await
        } else {
            Value::Null
        };
        Ok(
            json!({"appid":selected,"name":some(&info["name"],&label),"summary":info["summary"],"released":info["released"],
            "rating":info["rating"],"genres":rows(&info["genres"]),"coverUrl":asset(&app,"library_600x900.jpg"),
            "heroUrl":asset(&app,"library_hero.jpg"),"heroFallbackUrl":info["headerUrl"].as_str().map(str::to_owned).unwrap_or_else(||asset(&app,"header.jpg"))}),
        )
    }
    pub async fn hero_fallback(&self, appid: &Value) -> Option<String> {
        let app = id(appid);
        if app.is_empty() || !app.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(
            self.details(&app).await["headerUrl"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| asset(&app, "header.jpg")),
        )
    }
    pub async fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        if url.is_empty() {
            return Err("artwork URL unavailable".into());
        }
        let bytes = self.transport.get(url, true).await?;
        if bytes.len() > MAX_BYTES {
            return Err("artwork too large".into());
        }
        if bytes.len() < 2000 {
            return Err("asset too small to be artwork".into());
        }
        if !matches!(
            mime(&bytes),
            Some("image/jpeg" | "image/png" | "image/webp")
        ) {
            return Err("response is not supported artwork".into());
        }
        Ok(bytes)
    }
}
