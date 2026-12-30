//! Offline fixtures for the store and the live desktop cache. No test uses a
//! Steam account, a network connection or the user's application profile.
use super::{
    Profile, Service, set_poster,
    steam::{Steam, Transport},
};
use crate::library::key_for;
use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};
use tempfile::TempDir;
use url::Url;

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<(String, Instant)>>,
    unavailable: AtomicBool,
    header_only: AtomicBool,
    serial: AtomicU64,
}
impl Fake {
    fn urls(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(url, _)| url.clone())
            .collect()
    }
    fn count(&self, substring: &str) -> usize {
        self.urls()
            .iter()
            .filter(|url| url.contains(substring))
            .count()
    }
}
impl Transport for Arc<Fake> {
    async fn get(&self, url: &str, image: bool) -> Result<Vec<u8>, String> {
        self.calls
            .lock()
            .unwrap()
            .push((url.to_owned(), Instant::now()));
        // Let a second caller join the same operation while a response is pending.
        tokio::task::yield_now().await;
        if self.unavailable.load(SeqCst) {
            return Err("offline".into());
        }
        if !image {
            let result = if url.contains("/storesearch/") {
                json!({"items":[{"name":"Star Control","id":600},{"name":"Control","id":100}]})
            } else {
                json!({"100":{"success":true,"data":{"name":"Control","header_image":"https://shared.cloudflare.steamstatic.com/hashed/header.jpg",
                    "short_description":"Overview","release_date":{"date":"2020-08-27"},"metacritic":{"score":85},
                    "genres":[{"description":"A"},{"description":"B"},{"description":"C"},{"description":"D"}]}}})
            };
            return Ok(serde_json::to_vec(&result).unwrap());
        }
        if self.header_only.load(SeqCst) && !url.contains("/hashed/") {
            return Err("missing".into());
        }
        if url == "html" {
            return Ok(vec![b'<'; 3000]);
        }
        if url == "placeholder" {
            return Ok(vec![0xff; 500]);
        }
        let mut bytes = vec![0xff, 0xd8, 0xff];
        bytes.extend(url.bytes());
        bytes.resize(2100, self.serial.fetch_add(1, SeqCst) as u8);
        Ok(bytes)
    }
}

struct Host {
    root: TempDir,
    generation: AtomicU64,
    known: Mutex<Option<String>>,
    state: Mutex<Value>,
    readonly: AtomicBool,
}
impl Host {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
            generation: AtomicU64::new(0),
            known: Mutex::new(None),
            state: Mutex::new(json!({})),
            readonly: AtomicBool::new(false),
        }
    }
}
impl Profile for Host {
    fn root(&self) -> &Path {
        self.root.path()
    }
    fn with_identity<R>(&self, _: &str, source: &str, read: impl FnOnce(u64) -> R) -> Option<R> {
        if self
            .known
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|known| known != source)
        {
            return None;
        }
        Some(read(self.generation.load(SeqCst)))
    }
    fn record(&self, key: &str) -> Value {
        self.state.lock().unwrap()["art"][key].clone()
    }
    fn update<T>(&self, apply: impl FnOnce(&mut Value) -> T) -> anyhow::Result<T> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let result = apply(&mut next);
        anyhow::ensure!(!self.readonly.load(SeqCst), "disk full");
        *state = next;
        Ok(result)
    }
}

fn file(url: &Value) -> std::path::PathBuf {
    Url::parse(url.as_str().unwrap())
        .unwrap()
        .to_file_path()
        .unwrap()
}

#[tokio::test]
async fn searches_and_details_share_only_live_requests() {
    let fake = Arc::new(Fake::default());
    let store = Steam::new(fake.clone());
    let id = json!(100);
    let (one, two) = tokio::join!(
        store.look("Control [edition]", &Value::Null, false),
        store.look("Control - REPACK", &Value::Null, false)
    );
    assert_eq!(one.unwrap(), two.unwrap());
    assert_eq!(fake.count("storesearch"), 1);
    let (info, hero, fast) = tokio::join!(
        store.look("Game", &id, true),
        store.hero_fallback(&id),
        store.look("Game", &id, false)
    );
    let full = info.unwrap();
    assert_eq!(full["heroFallbackUrl"], hero.unwrap());
    assert_eq!(full["genres"], json!(["A", "B", "C"]));
    assert_eq!(full["released"], 2020);
    assert_eq!(full["rating"], 85);
    assert_eq!(fast.unwrap()["name"], "Game");
    assert_eq!(fake.count("appdetails"), 1);
    {
        let calls = fake.calls.lock().unwrap();
        assert!(calls[1].1.duration_since(calls[0].1) >= Duration::from_millis(300));
    }
    fake.unavailable.store(true, SeqCst);
    let (left, right) = tokio::join!(store.look("Game", &id, true), store.hero_fallback(&id));
    assert_eq!(left.unwrap()["heroFallbackUrl"], right.unwrap());
    assert_eq!(fake.count("appdetails"), 2);
    fake.unavailable.store(false, SeqCst);
    assert!(store.hero_fallback(&id).await.unwrap().contains("/hashed/"));
    assert_eq!(fake.count("appdetails"), 3);
    assert!(store.download("html").await.is_err());
    assert!(store.download("placeholder").await.is_err());
}

#[tokio::test]
async fn concurrent_images_merge_and_cooldown_survives_restart() {
    let host = Host::new();
    let dir = host.root().join("Game");
    let key = key_for(&dir);
    let fake = Arc::new(Fake::default());
    let service = Service::new(fake.clone());
    let id = json!(100);
    let fetch = |kind| service.fetch(&host, &dir, "Game", &id, kind, &Value::Null);
    let (a, b, h) = tokio::join!(fetch("cover"), fetch("cover"), fetch("hero"));
    assert_eq!(a, b);
    let record = host.record(&key);
    assert_eq!(record["cover"], a["cover"]);
    assert_eq!(record["hero"], h["hero"]);
    assert_eq!(fake.urls().len(), 2);
    let full = fetch("all").await;
    assert_eq!(full["summary"], "Overview");
    assert_eq!(fake.urls().len(), 3);
    let reopened = Service::new(fake.clone());
    let read = |kind| reopened.fetch(&host, &dir, "Game", &id, kind, &Value::Null);
    assert_eq!(read("all").await, full);
    assert_eq!(fake.urls().len(), 3);
    fs::remove_file(file(&a["cover"])).unwrap();
    fake.unavailable.store(true, SeqCst);
    let failed = read("cover").await;
    assert_eq!(failed["error"], "offline");
    assert_eq!(failed["hero"], h["hero"]);
    assert_eq!(failed["summary"], "Overview");
    fake.unavailable.store(false, SeqCst);
    assert!(fetch("cover").await["cover"].is_null());
    assert_eq!(fake.count("library_600x900"), 2);
    let ready = service
        .fetch(&host, &dir, "Game", &id, "cover", &json!({"retry":true}))
        .await;
    assert!(file(&ready["cover"]).is_file());
    assert_eq!(fake.count("library_600x900"), 3);
    let stale = json!({"invalidUrl":a["cover"]});
    let repaired = json!({"invalidUrl":ready["cover"]});
    service
        .fetch(&host, &dir, "Game", &id, "cover", &stale)
        .await;
    assert_eq!(fake.count("library_600x900"), 3);
    host.readonly.store(true, SeqCst);
    let rejected = service
        .fetch(&host, &dir, "Game", &id, "cover", &repaired)
        .await;
    assert_eq!(fake.count("library_600x900"), 4);
    assert_eq!(rejected["cover"], ready["cover"]);
    assert_eq!(host.record(&key)["cover"], ready["cover"]);
}

#[tokio::test]
async fn stale_claims_and_library_reset_cannot_publish_downloads() {
    for kind in ["cover", "tile"] {
        let host = Host::new();
        let game = host.root().join("Game");
        let key = key_for(&game);
        let fake = Arc::new(Fake::default());
        let service = Service::new(fake.clone());
        let old = json!(100);
        let new = json!(200);
        let delayed = service.fetch(&host, &game, "First", &old, kind, &Value::Null);
        let replace = async {
            while fake.urls().is_empty() {
                tokio::task::yield_now().await;
            }
            *host.known.lock().unwrap() = Some("steam:200".into());
            service.discover(0, &[json!({"key":key,"name":"Replacement","appid":200})]);
            service
                .fetch(&host, &game, "Replacement", &new, kind, &Value::Null)
                .await
        };
        let (stale, selected) = tokio::join!(biased;delayed,replace);
        assert_eq!(stale, json!({}));
        assert!(file(&selected[kind]).is_file());
        assert_eq!(host.record(&key)["sourceIdentity"], "steam:200");
        assert_eq!(
            service
                .fetch(&host, &game, "First", &old, kind, &Value::Null)
                .await,
            json!({})
        );
        assert_eq!(fs::read_dir(host.root().join("art")).unwrap().count(), 1);
        let repair = json!({"invalidUrl":selected[kind]});
        let retry = service.fetch(&host, &game, "Replacement", &new, kind, &repair);
        let reset = async {
            while fake.urls().len() < 3 {
                tokio::task::yield_now().await;
            }
            host.generation.fetch_add(1, SeqCst);
            *host.state.lock().unwrap() = json!({});
        };
        let (stale, ()) = tokio::join!(biased;retry,reset);
        assert_eq!(stale, json!({}));
        assert!(host.record(&key).is_null());
        assert_eq!(fs::read_dir(host.root().join("art")).unwrap().count(), 1);
    }
}

#[tokio::test]
async fn legacy_tile_and_hashed_header_follow_fallback_order() {
    let host = Host::new();
    let game = host.root().join("Game");
    let key = key_for(&game);
    let fake = Arc::new(Fake::default());
    let service = Service::new(fake.clone());
    fake.header_only.store(true, SeqCst);
    let result = service
        .fetch(&host, &game, "Control", &json!(100), "hero", &Value::Null)
        .await;
    assert!(file(&result["hero"]).is_file());
    let urls = fake.urls();
    assert_eq!(urls.len(), 4);
    assert!(urls[0].ends_with("library_hero.jpg"));
    assert!(urls[1].ends_with("100/header.jpg"));
    assert!(urls[2].contains("appdetails"));
    assert!(urls[3].contains("/hashed/"));
    let previous = result["hero"].clone();
    host.state.lock().unwrap()["art"][&key] = json!({"appid":292030,"cover":previous,"tile":previous,"hero":previous,"rules":super::RULES});
    let id = json!(292030);
    let missing = service
        .fetch(&host, &game, "Witcher", &id, "tile", &Value::Null)
        .await;
    assert_eq!(missing, json!({}));
    assert_eq!(host.record(&key)["sourceIdentity"], "steam:292030");
    assert_eq!(host.record(&key)["hero"], previous);
    assert!(host.record(&key)["tile"].is_null());
    assert_eq!(fake.count("292030"), 2);
    fake.header_only.store(false, SeqCst);
    service
        .fetch(&host, &game, "Witcher", &id, "tile", &Value::Null)
        .await;
    assert_eq!(fake.count("292030"), 2);
    let done = service
        .fetch(&host, &game, "Witcher", &id, "tile", &json!({"retry":true}))
        .await;
    assert!(file(&done["tile"]).is_file());
    assert_eq!(fake.count("292030"), 3);
    assert!(
        host.record(&key)["tileSource"]
            .as_str()
            .unwrap()
            .ends_with("capsule_616x353.jpg")
    );
}

#[test]
fn poster_replacement_only_retires_the_previously_committed_slot() {
    let host = Host::new();
    let game = host.root().join("Game");
    let key = key_for(&game);
    let source = host.root().join("custom.jpg");
    fs::write(&source, [0xff, 0xd8, 0xff]).unwrap();
    host.state.lock().unwrap()["posters"][&key] = json!(source);
    let first = set_poster(&host, &game, &source, "save failed").unwrap();
    let poster = file(&first);
    assert!(poster.is_file() && source.is_file());
    host.readonly.store(true, SeqCst);
    let error = set_poster(&host, &game, &source, "save failed").unwrap_err();
    assert_eq!(error.to_string(), "save failed");
    assert!(poster.is_file());
    assert_eq!(host.state.lock().unwrap()["posters"][&key], json!(poster));
    assert_eq!(
        fs::read_dir(host.root().join("posters")).unwrap().count(),
        1
    );
    host.readonly.store(false, SeqCst);
    let next = set_poster(&host, &game, &source, "save failed").unwrap();
    assert_ne!(next, first);
    assert!(file(&next).is_file() && !poster.exists());
}
