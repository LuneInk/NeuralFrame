//! Bounded folder discovery for games outside a store.
use super::{Game, basename, not_game, standalone};
use regex::Regex;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

pub(super) struct Entry {
    pub(super) name: String,
    pub(super) directory: bool,
    pub(super) file: bool,
}

// Ordering is significant for first-wins deduplication and the 512-entry
// launcher traversal budget. Windows enumeration order is not guaranteed.
pub(super) fn entries(dir: &Path) -> Vec<Entry> {
    let Ok(reader) = fs::read_dir(dir) else {
        return vec![];
    };
    let mut rows: Vec<_> = reader
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let kind = entry.file_type().ok()?;
            let name = entry.file_name().into_string().ok()?;
            Some(Entry {
                name,
                directory: kind.is_dir(),
                file: kind.is_file(),
            })
        })
        .collect();
    rows.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    rows
}

pub(super) fn system_dir(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "windows"
            | "winnt"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "users"
            | "$recycle.bin"
            | "system volume information"
            | "recovery"
            | "perflogs"
            | "config.msi"
            | "documents and settings"
            | "msocache"
            | "intel"
            | "amd"
            | "nvidia"
            | "drivers"
            | "temp"
            | "tmp"
            | "$windows.~bt"
            | "$windows.~ws"
            | "onedrivetemp"
            | "inetpub"
            | "node_modules"
    )
}

pub(super) fn library_name(name: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(games?|my ?games|steamlibrary|gog ?games|epic ?games|xbox ?games|origin ?games|repacks?|emulation|游戏|单机游戏|学习版|免安装.*)$"
    ).unwrap()
    });
    PATTERN.is_match(name)
}

pub(super) fn plumbing(name: &str) -> bool {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(steamapps|gamesave|gamesaves|workshop|downloading|shadercache|temp|tmp|backup|_dlss5_backup|reshade-shaders|host64|saves?|savegames?|redist|_?commonredist|installers?|setup|dlc|mods?|tools?)$"
    ).unwrap()
    });
    PATTERN.is_match(name)
}

pub(super) fn runnable(name: &str) -> bool {
    static HELPER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(unins|setup|install|vcredist|dxsetup|dotnet|oalinst|crashpad|launcher_installer|dgvoodoocpl|dlss5-feed-host)"
    ).unwrap()
    });
    name.get(name.len().saturating_sub(4)..)
        .is_some_and(|ext| ext.eq_ignore_ascii_case(".exe"))
        && !name.eq_ignore_ascii_case("crs-handler.exe")
        && !name.eq_ignore_ascii_case("crs-video.exe")
        && !HELPER.is_match(name)
}

pub(super) fn holds_game(dir: &Path, depth: u8, accept: fn(&Path) -> bool) -> bool {
    let rows = entries(dir);
    if rows
        .iter()
        .any(|e| e.file && runnable(&e.name) && accept(&dir.join(&e.name)))
    {
        return true;
    }
    depth > 0
        && rows.iter().any(|e| {
            e.directory && !plumbing(&e.name) && holds_game(&dir.join(&e.name), depth - 1, accept)
        })
}

pub(super) fn auto_roots(drives: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = vec![];
    for drive in drives {
        for entry in entries(drive) {
            if !entry.directory || system_dir(&entry.name) {
                continue;
            }
            let dir = drive.join(&entry.name);
            if library_name(&entry.name) {
                found.push(dir);
                continue;
            }
            let children: Vec<_> = entries(&dir)
                .into_iter()
                .filter(|row| row.directory)
                .collect();
            if !(2..=300).contains(&children.len()) {
                continue;
            }
            let required = children.len().div_ceil(2).max(2);
            // Stop probing when the same winning majority is already known.
            if children
                .iter()
                .filter(|child| holds_game(&dir.join(&child.name), 3, |_| true))
                .nth(required - 1)
                .is_some()
            {
                found.push(dir);
            }
        }
    }
    found
}

pub(super) fn games(root: &Path, manual: bool) -> Vec<Game> {
    const LABEL: &str = "My folders";
    static ENGINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(engine|binaries|content|plugins|saved|intermediate|shaders?|config|win64|wingdk|win32|x64|x86)$"
    ).unwrap()
    });
    if !root.is_dir() {
        return vec![];
    }
    if let Some(game) = standalone::recognize(root, Some(LABEL)) {
        return vec![game];
    }
    let single = || vec![Game::new(LABEL, root.to_owned(), basename(root))];
    if root.join(r"Engine\Binaries").is_dir() {
        return single();
    }
    let children: Vec<_> = entries(root)
        .into_iter()
        .filter(|e| {
            e.directory
                && !not_game(&e.name)
                && !ENGINE.is_match(&e.name)
                && !plumbing(&e.name)
                && holds_game(&root.join(&e.name), 3, |_| true)
        })
        .map(|e| Game::new(LABEL, root.join(&e.name), &e.name))
        .collect();
    if manual && children.is_empty() && holds_game(root, 3, |_| true) {
        single()
    } else {
        children
    }
}
