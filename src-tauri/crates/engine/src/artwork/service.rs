//! Per-directory artwork ownership and cache publication. Network I/O never
//! holds a profile lock. Every merge rechecks the owner against the live view.
use super::{
    RULES, cached, id, identity, image, local, matches_identity, on_disk, reusable, reusable_image,
    steam::{Flights, Http, Steam, Transport, text, tile_urls},
};
use crate::{library::key_for, storage};
use anyhow::Result;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

pub trait Profile: Sync {
    fn root(&self) -> &Path;
    /// Validate the caller and claim its slot under one library-view read.
    fn with_identity<R>(&self, key: &str, source: &str, read: impl FnOnce(u64) -> R) -> Option<R>;
    fn record(&self, key: &str) -> Value;
    fn update<T>(&self, apply: impl FnOnce(&mut Value) -> T) -> Result<T>;
    fn matches(&self, source: &str, reported: &str) -> bool {
        source == reported
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Default)]
struct Registry {
    sequence: u64,
    owners: HashMap<String, Arc<Owner>>,
}
struct Owner {
    key: String,
    source: String,
    generation: u64,
    sequence: u64,
}
impl Registry {
    fn claim(&mut self, generation: u64, key: &str, source: &str) -> Arc<Owner> {
        if let Some(owner) = self.owners.get(key)
            && owner.source == source
            && owner.generation == generation
        {
            return owner.clone();
        }
        self.sequence = self.sequence.wrapping_add(1);
        let owner = Arc::new(Owner {
            key: key.to_owned(),
            source: source.to_owned(),
            generation,
            sequence: self.sequence,
        });
        self.owners.insert(key.to_owned(), owner.clone());
        owner
    }
}

pub struct Service<T = Http> {
    registry: Mutex<Registry>,
    requests: Flights,
    steam: Steam<T>,
}
impl Default for Service<Http> {
    fn default() -> Self {
        Self::new(Http::default())
    }
}
impl<T: Transport> Service<T> {
    pub fn new(transport: T) -> Self {
        Self {
            registry: Mutex::new(Registry::default()),
            requests: Flights::default(),
            steam: Steam::new(transport),
        }
    }

    /// Called as the view is published, so even an unrequested replacement
    /// invalidates any older work still waiting on the network.
    pub fn discover(&self, generation: u64, games: &[Value]) {
        let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        registry
            .owners
            .retain(|_, owner| owner.generation == generation);
        for game in games {
            let key = text(&game["key"]);
            if !key.is_empty() {
                registry.claim(
                    generation,
                    key,
                    &identity(text(&game["name"]), &game["appid"]),
                );
            }
        }
    }

    pub async fn fetch<H: Profile>(
        &self,
        host: &H,
        dir: &Path,
        name: &str,
        appid: &Value,
        kind: &str,
        options: &Value,
    ) -> Value {
        let key = key_for(dir);
        let source = identity(name, appid);
        let Some(owner) = host.with_identity(&key, &source, |generation| {
            self.registry
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .claim(generation, &key, &source)
        }) else {
            return json!({});
        };
        let request = Live {
            service: self,
            host,
            owner,
            name,
            appid,
        };
        let mut cached = request.record();
        if cached.is_object() && text(&cached["sourceIdentity"]).is_empty() {
            cached["sourceIdentity"] = json!(source);
            let _ = host.update(|state| {
                if request.current() && matches_identity(&state["art"][&key], &source) {
                    state["art"][&key]["sourceIdentity"] = json!(source);
                }
            });
        }
        match kind {
            "tile" => request.tile(options).await,
            "cover" | "hero" => request.part(kind, None, options).await,
            _ => request.all(&cached).await,
        }
    }
}

struct Live<'a, T, H> {
    service: &'a Service<T>,
    host: &'a H,
    owner: Arc<Owner>,
    name: &'a str,
    appid: &'a Value,
}

fn visible(mut record: Value) -> Value {
    if !record.is_object() {
        record = json!({});
    }
    for kind in ["cover", "hero"] {
        if !on_disk(&record[kind]) {
            record[kind] = Value::Null;
        }
    }
    record
}
fn tile_only(tile: Value) -> Value {
    if tile.is_null() {
        json!({})
    } else {
        json!({"tile":tile})
    }
}
fn metadata(hit: &Value, full: bool) -> Value {
    let mut patch = json!({});
    for (name, value) in hit.as_object().into_iter().flatten() {
        if !matches!(
            name.as_str(),
            "cover" | "hero" | "tile" | "attempted" | "sourceIdentity"
        ) && (full || !value.is_null() && value.as_array().is_none_or(|list| !list.is_empty()))
        {
            patch[name] = value.clone();
        }
    }
    patch
}
fn app<'a>(appid: &'a Value, cached: &'a Value) -> &'a Value {
    if id(appid).is_empty() {
        &cached["appid"]
    } else {
        appid
    }
}

impl<T: Transport, H: Profile> Live<'_, T, H> {
    fn current(&self) -> bool {
        self.host
            .with_identity(&self.owner.key, &self.owner.source, |generation| {
                generation == self.owner.generation
                    && self
                        .service
                        .registry
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .owners
                        .get(&self.owner.key)
                        .is_some_and(|current| Arc::ptr_eq(current, &self.owner))
            })
            .unwrap_or(false)
    }

    fn record(&self) -> Value {
        if !self.current() {
            return Value::Null;
        }
        let row = self.host.record(&self.owner.key);
        if matches_identity(&row, &self.owner.source) {
            row
        } else {
            Value::Null
        }
    }

    fn remember(&self, patch: Value, kind: Option<&str>) -> Value {
        let result = self.host.update(|state| {
            if !self.current() {
                return json!({});
            }
            let owner = &self.owner;
            let mut record = cached(state, &owner.key, &owner.source).clone();
            if !record.is_object() {
                record = json!({})
            }
            for (name, value) in patch.as_object().into_iter().flatten() {
                record[name] = value.clone();
            }
            let timestamp = now();
            record["rules"] = json!(RULES);
            record["fetchedAt"] = json!(timestamp);
            record["sourceIdentity"] = json!(owner.source);
            if !record["attempted"].is_object() {
                record["attempted"] = json!({})
            }
            if let Some(kind) = kind {
                record["attempted"][kind] = json!(timestamp)
            }
            if !state["art"].is_object() {
                state["art"] = json!({})
            }
            state["art"][&owner.key] = record.clone();
            record
        });
        result.unwrap_or_else(|_| self.record())
    }

    fn reusable(&self, record: &Value, kind: &str, options: &Value) -> bool {
        if let (Some(source), Some(reported)) =
            (record[kind].as_str(), options["invalidUrl"].as_str())
            && self.host.matches(source, reported)
        {
            return false;
        }
        if options["retry"] == true && !on_disk(&record[kind]) {
            return false;
        }
        reusable_image(record, kind, now())
    }

    fn key(&self, kind: &str) -> String {
        format!("{}:{kind}", self.owner.sequence)
    }

    async fn lookup(&self, details: bool) -> Result<Value, String> {
        let key = self.key(if details { "details" } else { "images" });
        self.service
            .requests
            .share(key, async || {
                if !self.current() {
                    return Ok(Value::Null);
                }
                let cached = self.record();
                self.service
                    .steam
                    .look(self.name, app(self.appid, &cached), details)
                    .await
            })
            .await
    }

    async fn download(&self, url: &str, kind: &str) -> Result<Value, String> {
        if !self.current() {
            return Ok(Value::Null);
        }
        let bytes = self.service.steam.download(url).await?;
        if !self.current() {
            return Ok(Value::Null);
        }
        let hash = Sha256::digest(&bytes);
        let file = self
            .host
            .root()
            .join("art")
            .join(format!("{}-{kind}-{hash:x}.jpg", self.owner.key));
        storage::atomic_write(&file, &bytes, false).map_err(|e| e.to_string())?;
        Ok(local(&json!(file), true))
    }

    async fn part(&self, kind: &str, known: Option<&Value>, options: &Value) -> Value {
        if !self.current() {
            return json!({});
        }
        let record = self.record();
        if self.reusable(&record, kind, options) {
            return visible(record);
        }
        self.service
            .requests
            .share(self.key(kind), async || {
                let mut error = None;
                let hit = if let Some(hit) = known {
                    hit.clone()
                } else {
                    self.lookup(false).await.unwrap_or_else(|e| {
                        error = Some(e);
                        Value::Null
                    })
                };
                if !self.current() {
                    return Ok(json!({}));
                }
                let mut tried = HashSet::new();
                let mut image = Value::Null;
                let mut urls = vec![text(&hit[format!("{kind}Url")]).to_owned()];
                if kind == "hero" {
                    urls.push(text(&hit["heroFallbackUrl"]).to_owned())
                }
                for i in 0..=urls.len() {
                    if !self.current() {
                        return Ok(json!({}));
                    }
                    let url = if let Some(value) = urls.get(i) {
                        value.clone()
                    } else if kind == "hero" {
                        self.service
                            .steam
                            .hero_fallback(&hit["appid"])
                            .await
                            .unwrap_or_default()
                    } else {
                        break;
                    };
                    if url.is_empty() || !tried.insert(url.clone()) {
                        continue;
                    }
                    match self.download(&url, kind).await {
                        Ok(value) if !value.is_null() => {
                            image = value;
                            break;
                        }
                        Err(e) => error = Some(e),
                        _ => (),
                    }
                }
                if !self.current() {
                    return Ok(json!({}));
                }
                let mut patch = metadata(&hit, false);
                patch[kind] = if image.is_null() {
                    visible(self.record())[kind].clone()
                } else {
                    image.clone()
                };
                let mut result = visible(self.remember(patch, Some(kind)));
                if image.is_null()
                    && let Some(error) = error
                {
                    result["error"] = json!(error)
                }
                Ok(result)
            })
            .await
            .unwrap_or_else(|_| json!({}))
    }

    async fn tile(&self, options: &Value) -> Value {
        if !self.current() {
            return json!({});
        }
        let cached = self.record();
        let existing = image(&cached, "tile", self.appid);
        let id = app(self.appid, &cached);
        let legacy = super::id(id) == "292030"
            && cached["tile"].is_string()
            && text(&cached["tileSource"]).is_empty();
        if !legacy && self.reusable(&cached, "tile", options) {
            return tile_only(existing);
        }
        self.service
            .requests
            .share(self.key("tile"), async || {
                let mut hit = Value::Null;
                let mut urls = tile_urls(self.name, id);
                if urls.is_empty() {
                    hit = self.lookup(false).await.unwrap_or_default();
                    urls = tile_urls(self.name, &hit["appid"]);
                }
                let mut patch = metadata(&hit, false);
                for url in urls {
                    if !self.current() {
                        return Ok(json!({}));
                    }
                    if let Ok(tile) = self.download(&url, "tile").await
                        && !tile.is_null()
                    {
                        patch["tile"] = tile;
                        patch["tileSource"] = json!(url);
                        let record = self.remember(patch, Some("tile"));
                        return Ok(tile_only(image(&record, "tile", self.appid)));
                    }
                }
                if !self.current() {
                    return Ok(json!({}));
                }
                let previous = image(&self.record(), "tile", self.appid);
                patch["tile"] = previous.clone();
                self.remember(patch, Some("tile"));
                Ok(tile_only(previous))
            })
            .await
            .unwrap_or_else(|_| json!({}))
    }

    async fn all(&self, cached: &Value) -> Value {
        let complete = !cached["attempted"].is_object()
            || (!cached["attempted"]["cover"].is_null()
                && !cached["attempted"]["hero"].is_null()
                && !cached["detailsFetchedAt"].is_null());
        if complete && reusable(cached, now()) {
            return visible(cached.clone());
        }
        self.service
            .requests
            .share(self.key("all"), async || {
                let hit = self.lookup(true).await.unwrap_or_default();
                if !self.current() {
                    return Ok(json!({}));
                }
                tokio::join!(
                    self.part("cover", Some(&hit), &Value::Null),
                    self.part("hero", Some(&hit), &Value::Null)
                );
                if !self.current() {
                    return Ok(json!({}));
                }
                let mut patch = metadata(&hit, true);
                patch["detailsFetchedAt"] = json!(now());
                Ok(visible(self.remember(patch, None)))
            })
            .await
            .unwrap_or_else(|_| json!({}))
    }
}

/// Keep the last published cover until the new profile has been committed.
/// A legacy custom path outside this game's poster slot is never deleted.
pub fn set_poster(
    host: &impl Profile,
    dir: &Path,
    source: &Path,
    save_error: &str,
) -> Result<Value> {
    let key = key_for(dir);
    let folder = host.root().join("posters");
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let dest = storage::checked_child(
        host.root(),
        &format!("posters/{key}-{}.{ext}", uuid::Uuid::new_v4()),
    )?;
    super::import(source, &dest)?;
    let previous = host.update(|state| {
        if !state["posters"].is_object() {
            state["posters"] = json!({})
        }
        std::mem::replace(&mut state["posters"][&key], json!(dest))
    });
    let Ok(previous) = previous else {
        let _ = std::fs::remove_file(&dest);
        anyhow::bail!("{}", save_error)
    };
    if let Some(file) = previous.as_str().map(Path::new)
        && file.parent() == Some(folder.as_path())
        && file != dest
        && let Some(name) = file.file_name().and_then(|s| s.to_str())
        && let Some((stem, ext)) = name.to_ascii_lowercase().rsplit_once('.')
        && matches!(ext, "png" | "jpg" | "jpeg" | "webp")
        && (stem == key
            || stem.strip_prefix(&format!("{key}-")).is_some_and(|suffix| {
                suffix.len() == 36 && suffix.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
            }))
        && let Ok(file) = storage::checked_child(host.root(), &format!("posters/{name}"))
    {
        let _ = std::fs::remove_file(file);
    }
    Ok(local(&json!(dest), false))
}
