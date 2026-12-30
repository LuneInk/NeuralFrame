//! Xbox app and Microsoft Store discovery.
use super::{
    Game, Source, basename, folders, key, not_game, read_metadata, read_text, real_path, resolve,
};
use regex::Regex;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::LazyLock,
};

static PACKAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[^_]+_[0-9][0-9.]*_[^_]*__[^_]+$").unwrap());

fn gaming_root(drive: &Path) -> Option<PathBuf> {
    let bytes = read_metadata(&drive.join(".GamingRoot"), 128 * 1024)?;
    if bytes.len() < 10 || !bytes.starts_with(b"RGBX") {
        return None;
    }
    let units: Vec<_> = bytes[8..]
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .take_while(|&c| c != 0)
        .collect();
    let path = String::from_utf16(&units).ok()?;
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    let root = resolve(&drive.join(path));
    root.exists().then_some(root)
}

fn game_folder(dir: &Path) -> bool {
    let content = dir.join("Content");
    content.is_dir()
        && (content.join("MicrosoftGame.config").exists()
            || folders::holds_game(&content, 1, |_| true))
}

// A StoreId in a related product, comment or CDATA block is not evidence
// of this game's identity. Reject ambiguous or structurally incomplete XML.
fn product_id(xml: &str) -> Option<String> {
    static IGNORED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->|<!\[CDATA\[.*?\]\]>|<\?.*?\?>").unwrap());
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<(/?)([a-zA-Z0-9_.:-]+)(?-u:\b)(?:[^>"']|"[^"]*"|'[^']*')*>"#).unwrap()
    });
    let clean = IGNORED.replace_all(xml, "");
    let mut stack = vec![];
    let mut start = None;
    let mut result = None;
    for found in TAG.captures_iter(&clean) {
        let tag = found.get(0)?;
        let name = found.get(2)?.as_str();
        if &found[1] == "/" {
            if stack.pop()? != name {
                return None;
            }
            if stack.as_slice() == ["Game"] && name == "StoreId" {
                let id = clean[start.take()?..tag.start()]
                    .trim()
                    .to_ascii_lowercase();
                if id.len() != 12
                    || !id.bytes().all(|c| c.is_ascii_alphanumeric())
                    || result.as_ref().is_some_and(|previous| previous != &id)
                {
                    return None;
                }
                result = Some(id);
            }
        } else if !tag.as_str().ends_with("/>") {
            if stack.as_slice() == ["Game"] && name == "StoreId" {
                start = Some(tag.end());
            }
            stack.push(name);
        }
    }
    if stack.is_empty() { result } else { None }
}

fn property(re: &Regex, text: &str) -> Option<String> {
    let s = re.captures(text)?.get(1)?.as_str().trim();
    (!s.is_empty()).then(|| s.to_owned())
}

#[derive(Default)]
struct Metadata {
    name: Option<String>,
    identity: Option<String>,
    product: Option<String>,
}

impl Metadata {
    fn read(dir: &Path) -> Self {
        static NAME: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i)DefaultDisplayName\s*=\s*"([^"]+)""#).unwrap());
        static ID: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i)<Identity\b[^>]*\bName\s*=\s*"([^"]+)""#).unwrap());
        let mut info = Self::default();
        for config in [r"Content\MicrosoftGame.config", "MicrosoftGame.config"] {
            let Some(text) = read_text(&dir.join(config)) else {
                continue;
            };
            info.name = info.name.or_else(|| property(&NAME, &text));
            info.identity = info.identity.or_else(|| property(&ID, &text));
            info.product = info.product.or_else(|| product_id(&text));
        }
        info.name = info
            .name
            .filter(|name| !name.to_ascii_lowercase().starts_with("ms-resource:"));
        let folder = basename(dir);
        info.identity = info
            .identity
            .or_else(|| {
                PACKAGE
                    .is_match(folder)
                    .then(|| folder.split('_').next().unwrap_or_default().to_owned())
            })
            .map(|s| s.to_lowercase());
        info
    }
}

fn title(dir: &Path) -> String {
    static CAMEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([a-z0-9])([A-Z])").unwrap());
    let folder = basename(dir);
    if !PACKAGE.is_match(folder) {
        return folder.to_owned();
    }
    let last = folder
        .split('_')
        .next()
        .and_then(|s| s.rsplit('.').next())
        .filter(|s| !s.is_empty())
        .unwrap_or(folder);
    CAMEL.replace_all(last, "$1 $2").trim().to_owned()
}

#[derive(Default)]
struct Installations {
    by_dir: HashMap<PathBuf, usize>,
    by_identity: HashMap<String, usize>,
    games: Vec<Game>,
}

impl Installations {
    fn add(&mut self, dir: PathBuf, id: Option<String>) {
        let dir = resolve(&dir);
        let normalized = key(&dir);
        let meta = Metadata::read(&dir);
        let existing = self
            .by_dir
            .get(&normalized)
            .or_else(|| self.by_identity.get(meta.identity.as_ref()?));
        if let Some(&index) = existing {
            let game = &mut self.games[index];
            if let Source::Xbox {
                store_id,
                product_id,
            } = &mut game.source
            {
                if store_id.is_none() {
                    *store_id = meta.identity.or_else(|| id.clone());
                }
                if product_id.is_none() {
                    *product_id = meta.product;
                }
            }
            if game.id.is_none() {
                game.id = id;
            }
            return;
        }
        let name = meta.name.unwrap_or_else(|| title(&dir));
        if not_game(&name) {
            return;
        }
        let index = self.games.len();
        let mut game = Game::new("Xbox", dir, &name);
        self.by_dir.insert(normalized, index);
        if let Some(identity) = &meta.identity {
            self.by_identity.insert(identity.clone(), index);
        }
        game.source = Source::Xbox {
            store_id: meta.identity.or_else(|| id.clone()),
            product_id: meta.product,
        };
        game.id = id;
        self.games.push(game);
    }
}

pub(super) fn games(drives: &[PathBuf], packages: &[PathBuf]) -> Vec<Game> {
    let mut found = Installations::default();
    for drive in drives {
        let Some(root) = gaming_root(drive) else {
            continue;
        };
        for entry in folders::entries(&root) {
            if !entry.directory || folders::plumbing(&entry.name) {
                continue;
            }
            let dir = root.join(entry.name);
            if game_folder(&dir) {
                found.add(dir, None);
            }
        }
    }
    for package in packages {
        let Some(raw) = package.to_str() else {
            continue;
        };
        let package = Path::new(
            raw.strip_prefix(r"\\?\")
                .unwrap_or(raw)
                .trim_end_matches(['/', '\\']),
        );
        if !package.exists() {
            continue;
        }
        let real = real_path(package).unwrap_or_else(|| package.to_owned());
        let game = if basename(&real).eq_ignore_ascii_case("content") {
            real.parent()
                .filter(|parent| game_folder(parent))
                .unwrap_or(&real)
        } else {
            &real
        };
        found.add(game.to_owned(), Some(basename(package).to_owned()));
    }
    found.games
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_requires_a_single_unambiguous_root_store_id() {
        let tag = "<StoreId>9NGCpxqg3nlz</StoreId>";
        let related = "<StoreId>C3KN7PZXPP2M</StoreId>";
        assert_eq!(product_id(&format!("<?xml version=\"1\"?><Game><!-- {related} --><Child>{related}</Child><![CDATA[{related}]]>{tag}{tag}</Game>")).as_deref(), Some("9ngcpxqg3nlz"));
        for invalid in [
            format!("<Game>{related}{tag}</Game>"),
            format!("<Game><Child>{tag}</Child></Game>"),
            format!("<Game>{tag}</Other>"),
            format!("<Game>{tag}"),
            format!("<game>{tag}</game>"),
            "<Game><StoreId>not a product</StoreId></Game>".into(),
        ] {
            assert!(product_id(&invalid).is_none());
        }
    }
}
