//! Game discovery independent of the launcher process or desktop UI.
//!
//! The desktop owns mutation, metadata caches and the user's individual manual
//! games. This module only reads installed launchers and explicitly selected
//! shelves. A missing or unreadable launcher never prevents other discoveries.
pub mod aliases;
pub mod cards;
pub mod compatibility;
pub mod details;
mod folders;
pub mod foreign;
pub mod inspection;
pub mod moves;
mod preferences;
pub mod report;
pub mod routes;
pub use preferences::{
    api_preference, effective, key_for, preference_key, read_preference, reshade_proxy, valid_api,
    with_game_api, write_preference,
};
mod standalone;
mod steam;
pub use steam::miles;
pub mod version;
mod xbox;

use crate::discovery::{self, Registration};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Debug, Deserialize, Default, PartialEq, Eq, Clone)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub folders: Vec<PathBuf>,
    pub scan_drives: bool,
    pub excluded_roots: Vec<PathBuf>,
    pub manual_only: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Library {
    pub games: Vec<Game>,
    pub roots: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    pub launcher: String,
    pub id: Option<String>,
    pub name: String,
    pub dir: PathBuf,
    pub poster: Option<Poster>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_aliases: Option<Vec<String>>,
    #[serde(flatten)]
    pub source: Source,
}

#[derive(Debug, Serialize)]
pub struct Poster {
    pub file: PathBuf,
    pub tall: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Artwork {
    pub hero: Option<PathBuf>,
    pub tile: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Source {
    Steam {
        steam_root: PathBuf,
        proton_prefix: Option<PathBuf>,
        #[serde(skip_serializing_if = "Option::is_none")]
        state_flags: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        artwork: Option<Artwork>,
    },
    Xbox {
        store_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        product_id: Option<String>,
    },
    Epic {
        #[serde(skip_serializing_if = "Option::is_none")]
        epic_slug: Option<String>,
        manifest_title: bool,
    },
    Plain {},
}

impl Game {
    fn new(launcher: &str, dir: PathBuf, name: &str) -> Self {
        Self {
            launcher: launcher.into(),
            id: None,
            name: name.into(),
            dir,
            poster: None,
            search_aliases: None,
            source: Source::Plain {},
        }
    }

    fn shared_stub(&self) -> bool {
        matches!(self.source, Source::Steam{state_flags:Some(flags),..} if flags & 64 != 0)
    }

    fn canonicalize(&mut self) {
        let lower = self.name.to_lowercase();
        if (lower.contains("cyberpunk") || lower.contains("phantom liberty"))
            && self.dir.join(r"bin\x64\Cyberpunk2077.exe").exists()
        {
            self.name = "Cyberpunk 2077".into();
            if let Source::Steam { artwork, .. } = &mut self.source
                && self.id.as_deref() != Some("1091500")
            {
                self.id = Some("1091500".into());
                self.poster = None;
                if artwork.is_some() {
                    *artwork = Some(Artwork::default());
                }
            }
        }
    }

    fn replaces(&self, previous: &Self) -> bool {
        static DLC: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)(?-u:\bdlc\b)|phantom liberty").unwrap());
        !self.shared_stub()
            && (previous.shared_stub()
                || (!DLC.is_match(&self.name)
                    && (DLC.is_match(&previous.name)
                        || (previous.launcher.starts_with("My folders")
                            && !self.launcher.starts_with("My folders")))))
    }
}

fn basename(path: &Path) -> &str {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}

use crate::windows_path::resolve;

fn key(path: &Path) -> PathBuf {
    PathBuf::from(crate::windows_path::key(path))
}

pub(crate) fn real_path(path: &Path) -> Option<PathBuf> {
    let canonical = path.canonicalize().ok()?;
    let text = canonical.to_str()?;
    if let Some(network) = text.strip_prefix(r"\\?\UNC\") {
        return Some(PathBuf::from(format!(r"\\{network}")));
    }
    Some(PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)))
}

// Node's fs.realpathSync preserves DOS short names on ordinary directories.
// Windows canonicalization expands them. Keep the caller's spelling for keys
// and receipts only if expanding that spelling produces the physical path and
// no directory along the way is a junction or another reparse point.
pub(crate) fn recorded_spelling(dir: &Path, physical: PathBuf) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;

    let supplied = resolve(dir);
    if key(&supplied) == key(&physical) || crate::storage::verify_parents(&supplied).is_err() {
        return physical;
    }
    let short: Vec<u16> = supplied.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut buffer = vec![0; physical.as_os_str().encode_wide().count() + 1];
    // SAFETY: short is NUL-terminated. The output buffer is writable for the
    // specified number of UTF-16 units, including space for the terminator.
    let n = unsafe { GetLongPathNameW(short.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) }
        as usize;
    if n > 0 && n < buffer.len() {
        let expanded = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..n]));
        if key(&expanded) == key(&physical) {
            return supplied;
        }
    }
    physical
}

pub(crate) fn recorded_directory(dir: &Path) -> Option<PathBuf> {
    Some(recorded_spelling(dir, real_path(dir)?))
}

// A launcher file is metadata. A directory or multi-gigabyte game asset
// accidentally named as metadata must not exhaust the rule service.
fn read_metadata(path: &Path, max: u64) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let info = file.metadata().ok()?;
    if !info.is_file() || info.len() > max {
        return None;
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    ((bytes.len() as u64) <= max).then_some(bytes)
}

fn read_text(path: &Path) -> Option<String> {
    read_metadata(path, 16 * 1024 * 1024).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn not_game(title: &str) -> bool {
    static TOOLS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)redistributabl|steamworks common|directx|vcredist|proton|steam linux runtime|soundtrack").unwrap()
    });
    TOOLS.is_match(title)
}

fn dedupe(games: Vec<Game>) -> Vec<Game> {
    let mut indices = HashMap::new();
    let mut out = Vec::new();
    for mut game in games {
        game.canonicalize();
        let index = *indices.entry(key(&game.dir)).or_insert(out.len());
        if index == out.len() {
            out.push(game);
        } else if game.replaces(&out[index]) {
            out[index] = game;
        }
    }
    out
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EpicManifest {
    install_location: PathBuf,
    app_name: Option<String>,
    display_name: Option<String>,
    main_game_app_name: Option<String>,
    product_slug: Option<String>,
    #[serde(default, rename = "bIsIncompleteInstall")]
    incomplete: bool,
}

fn epic(root: &Path) -> Vec<Game> {
    static ADD_ON: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?-u:\b(?:dlc|soundtrack|artbook)\b)").unwrap());
    folders::entries(root)
        .into_iter()
        .filter(|entry| entry.name.ends_with(".item"))
        .filter_map(|entry| {
            let bytes = read_metadata(&root.join(entry.name), 16 * 1024 * 1024)?;
            let item: EpicManifest = serde_json::from_slice(&bytes).ok()?;
            if !item.install_location.exists() {
                return None;
            }
            let title = item.display_name.as_deref().filter(|s| !s.is_empty());
            if not_game(title.unwrap_or_default()) {
                return None;
            }
            let id = item.app_name.as_deref().filter(|s| !s.is_empty());
            let name = title
                .or(id)
                .unwrap_or_else(|| basename(&item.install_location));
            let mut game = Game::new("Epic Games", item.install_location.clone(), name);
            if !item.incomplete
                && item
                    .main_game_app_name
                    .as_deref()
                    .is_none_or(|s| s.is_empty() || Some(s) == id)
                && !ADD_ON.is_match(title.unwrap_or_default())
            {
                game.source = Source::Epic {
                    epic_slug: item.product_slug,
                    manifest_title: title.is_some() && id.is_some(),
                };
            }
            game.id = item.app_name;
            Some(game)
        })
        .collect()
}

fn registered(store: &str, records: Vec<Registration>) -> impl Iterator<Item = Game> + '_ {
    records.into_iter().filter_map(move |record| {
        if record.location.is_empty() {
            return None;
        }
        let mut dir = PathBuf::from(record.location);
        if store == "Ubisoft" {
            dir = resolve(&dir);
        }
        let name = if store == "GOG" && !record.title.is_empty() {
            record.title
        } else {
            basename(&dir).to_owned()
        };
        if !dir.exists() || not_game(&name) {
            return None;
        }
        let mut game = Game::new(store, dir, &name);
        game.id = Some(record.name);
        Some(game)
    })
}

/// Snapshot of launcher locations. Supplying it explicitly also lets offline
/// verification use the same code without touching the real Windows registry.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Sources {
    pub steam_root: Option<PathBuf>,
    pub steam_language: Option<String>,
    pub epic_manifests: Option<PathBuf>,
    pub gog: Vec<Registration>,
    pub ubisoft: Vec<Registration>,
    pub drives: Vec<PathBuf>,
    pub xbox_packages: Vec<PathBuf>,
    pub standalone: Vec<Registration>,
}

impl Sources {
    pub fn system() -> Self {
        Self {
            steam_root: discovery::steam_value("SteamPath")
                .map(|s| PathBuf::from(s.replace('/', r"\"))),
            steam_language: discovery::steam_value("Language"),
            epic_manifests: Some(PathBuf::from(
                r"C:\ProgramData\Epic\EpicGamesLauncher\Data\Manifests",
            )),
            gog: discovery::registrations("gog").unwrap_or_default(),
            ubisoft: discovery::registrations("ubisoft").unwrap_or_default(),
            drives: discovery::drives().into_iter().map(PathBuf::from).collect(),
            xbox_packages: discovery::xbox_roots()
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            standalone: discovery::registrations("standalone").unwrap_or_default(),
        }
    }
}

pub fn discover(options: &Options) -> Library {
    let sources = if options.manual_only {
        Sources::default()
    } else {
        Sources::system()
    };
    discover_from(options, sources)
}

pub fn discover_from(options: &Options, sources: Sources) -> Library {
    let excluded: Vec<_> = options
        .excluded_roots
        .iter()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| key(p))
        .collect();
    let include = |dir: &Path| {
        if excluded.is_empty() {
            return true;
        }
        let dir = key(dir);
        !excluded.iter().any(|parent| dir.starts_with(parent))
    };
    let mut games = Vec::new();
    let mut roots = Vec::new();
    if !options.manual_only {
        if let Some(base) = sources.steam_root {
            games.extend(steam::games(&base, sources.steam_language.as_deref()));
        }
        if let Some(cache) = sources.epic_manifests {
            games.extend(epic(&cache));
        }
        games.extend(registered("GOG", sources.gog));
        games.extend(registered("Ubisoft", sources.ubisoft));
        games.extend(xbox::games(&sources.drives, &sources.xbox_packages));
        games.extend(standalone::games(&sources.drives, &sources.standalone));
        if options.scan_drives {
            roots = folders::auto_roots(&sources.drives);
            roots.retain(|dir| include(dir));
            for root in &roots {
                games.extend(folders::games(root, false));
            }
        }
    }
    for root in &options.folders {
        games.extend(folders::games(root, true));
    }
    games.retain(|game| include(&game.dir));
    Library {
        games: dedupe(games),
        roots,
    }
}

pub(crate) fn compare_names(left: &str, right: &str, numeric: bool) -> std::cmp::Ordering {
    use std::{cmp::Ordering, ptr::null};
    use windows_sys::Win32::Globalization::{
        CSTR_EQUAL, CSTR_GREATER_THAN, CSTR_LESS_THAN, CompareStringEx, SORT_DIGITSASNUMBERS,
    };
    if left.len() > i32::MAX as usize || right.len() > i32::MAX as usize {
        return left.cmp(right);
    }
    let a = left.encode_utf16().collect::<Vec<_>>();
    let b = right.encode_utf16().collect::<Vec<_>>();
    // SAFETY: Both UTF-16 buffers live for the call. A null locale requests
    // the user default. The lengths are checked before the cast.
    match unsafe {
        CompareStringEx(
            null(),
            if numeric { SORT_DIGITSASNUMBERS } else { 0 },
            a.as_ptr(),
            a.len() as i32,
            b.as_ptr(),
            b.len() as i32,
            null(),
            null(),
            0,
        )
    } {
        CSTR_LESS_THAN => Ordering::Less,
        CSTR_GREATER_THAN => Ordering::Greater,
        CSTR_EQUAL => Ordering::Equal,
        _ => left.cmp(right),
    }
}
