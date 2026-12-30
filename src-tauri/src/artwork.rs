//! A cover is addressed by an opaque ID returned by the desktop backend. A
//! renderer cannot request an arbitrary path via the custom protocol.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::Mutex,
};
use tauri::http::Response;
#[cfg(windows)]
mod requests;
#[cfg(windows)]
pub use requests::{CHANNELS, handle};

const ORIGIN: &str = if cfg!(windows) {
    "http://nf-art.localhost/"
} else {
    "nf-art://localhost/"
};
fn token(url: &str) -> String {
    format!("{:x}", Sha256::digest(url.as_bytes()))
}
pub fn matches(source: &str, displayed: &str) -> bool {
    source.starts_with("file:///")
        && displayed
            .strip_prefix(ORIGIN)
            .is_some_and(|id| id == token(source))
}
fn convert(value: &mut Value, eligible: bool, files: &mut Vec<(String, PathBuf)>) {
    match value {
        Value::Object(obj) => {
            let poster = obj.get("tall").is_some_and(Value::is_boolean);
            for (key, v) in obj.iter_mut() {
                convert(
                    v,
                    matches!(key.as_str(), "cover" | "tile" | "hero") || poster && key == "url",
                    files,
                )
            }
        }
        Value::Array(arr) => {
            for v in arr {
                convert(v, false, files)
            }
        }
        Value::String(s) if eligible && s.starts_with("file:///") => {
            let path = url::Url::parse(s).ok().and_then(|u| u.to_file_path().ok());
            if let Some(p) = path.filter(|p| {
                p.is_absolute()
                    && !p.to_string_lossy().starts_with(r"\\")
                    && p.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                        matches!(
                            s.to_lowercase().as_str(),
                            "png" | "jpg" | "jpeg" | "gif" | "avif" | "bmp" | "webp"
                        )
                    })
            }) {
                let id = token(s);
                *s = format!("{ORIGIN}{id}");
                files.push((id, p));
            } else {
                *value = Value::Null
            }
        }
        _ => (),
    }
}
const CAPACITY: usize = 16_384;

#[derive(Default)]
struct Index {
    files: HashMap<String, PathBuf>,
    order: VecDeque<String>,
}
#[derive(Default)]
pub struct Artwork {
    index: Mutex<Index>,
    #[cfg(windows)]
    pub service: neuralframe_engine::artwork::Service,
}

fn valid(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Artwork {
    pub fn present(&self, channel: &str, mut value: Value) -> Value {
        if matches!(
            channel,
            "library"
                | "recents"
                | "details"
                | "art-fetch"
                | "set-poster"
                | "scan-cards"
                | "games-batch-scan-state"
                | "games-batch-scan"
        ) {
            let mut files = Vec::new();
            convert(&mut value, channel == "set-poster", &mut files);
            if !files.is_empty() {
                self.register(files)
            }
        }
        value
    }

    pub fn register(&self, items: Vec<(String, PathBuf)>) {
        let mut index = self.index.lock().unwrap();
        for (id, path) in items {
            if !valid(&id) || !path.is_absolute() || index.files.contains_key(&id) {
                continue;
            }
            if index.order.len() >= CAPACITY
                && let Some(stale) = index.order.pop_front()
            {
                index.files.remove(&stale);
            }
            index.order.push_back(id.clone());
            index.files.insert(id, path);
        }
    }
    fn read(&self, id: &str) -> Option<(&'static str, Vec<u8>)> {
        if !valid(id) {
            return None;
        }
        let path = self.index.lock().ok()?.files.get(id)?.clone();
        neuralframe_engine::artwork::read(&path).ok()
    }
    pub fn respond(&self, path: &str) -> Response<Vec<u8>> {
        let builder = Response::builder()
            .header("X-Content-Type-Options", "nosniff")
            .header("Content-Security-Policy", "default-src 'none'")
            .header("Cache-Control", "private, no-cache");
        match path.strip_prefix('/').and_then(|id| self.read(id)) {
            Some((kind, data)) => builder.header("Content-Type", kind).body(data).unwrap(),
            None => builder.status(404).body(Vec::new()).unwrap(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn poster_and_art_fetch_use_the_same_opaque_url_as_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("封面 #1.webp");
        std::fs::write(&path, b"RIFF\x04\x00\x00\x00WEBP").unwrap();
        let source = url::Url::from_file_path(&path).unwrap().to_string();
        let art = Artwork::default();
        let preset = art.present("set-poster", serde_json::json!(source));
        let result = art.present(
            "art-fetch",
            serde_json::json!({"cover":source,"hero":source,"tile":source}),
        );
        let library = art.present(
            "library",
            serde_json::json!([{"poster":{"url":source,"tall":true},"tile":source,"hero":source}]),
        );
        assert_eq!(library[0]["poster"]["url"], preset);
        for field in ["cover", "hero", "tile"] {
            assert_eq!(result[field], preset);
        }
        let displayed = preset.as_str().unwrap();
        assert!(matches(&source, displayed));
        assert!(!matches(&format!("{source}?v=2"), displayed));
        assert!(!displayed.contains("webp"));
        assert_eq!(
            art.respond(url::Url::parse(displayed).unwrap().path())
                .headers()["content-type"],
            "image/webp"
        );
        assert_eq!(art.index.lock().unwrap().files.len(), 1);
    }

    #[test]
    fn only_delivers_registered_images() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("海报.jpg");
        let art = Artwork::default();
        let id = "a".repeat(64);
        let url = format!("/{id}");
        std::fs::write(&path, b"\xff\xd8\xff\xe1").unwrap();
        assert_eq!(art.respond(&url).status(), 404);
        art.register(vec![(id, path.clone())]);
        assert_eq!(art.respond(&url).headers()["content-type"], "image/jpeg");
        assert_eq!(art.respond("/../other.jpg").status(), 404);
        std::fs::write(&path, b"<script>bad()</script>").unwrap();
        assert_eq!(art.respond(&url).status(), 404);
    }
}
