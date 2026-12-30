//! Steam libraries, manifests and local artwork.
use super::{Artwork, Game, Poster, Source, folders, key, not_game, read_text};
use crate::pe::Pe;
use regex::Regex;
use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

fn libraries(root: &Path) -> Vec<PathBuf> {
    static VDF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""path"\s+"([^"]+)""#).unwrap());
    let mut libs = vec![root.to_owned()];
    if let Some(vdf) = read_text(&root.join(r"steamapps\libraryfolders.vdf")) {
        let mut seen = HashSet::from([root.to_owned()]);
        for pair in VDF.captures_iter(&vdf) {
            let path = PathBuf::from(pair[1].replace(r"\\", r"\"));
            if seen.insert(path.clone()) {
                libs.push(path);
            }
        }
    }
    libs
}

fn artwork(base: &Path, id: &str, language: Option<&str>) -> (Option<Poster>, Artwork) {
    let cache = base.join(r"appcache\librarycache");
    let dir = cache.join(id);
    // Only The Witcher 3 uses the per-language hashed layout in the legacy
    // library. Never enumerate the root cache or unrelated app directories.
    let hashes: Vec<_> = if id == "292030" {
        folders::entries(&dir)
            .into_iter()
            .filter(|e| {
                e.directory && e.name.len() == 40 && e.name.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .map(|e| e.name)
            .collect()
    } else {
        vec![]
    };
    let mut suffixes = vec![];
    if let Some(tag) = language
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    {
        suffixes.push(format!("_{}", tag.to_ascii_lowercase()));
    }
    suffixes.push(String::new());
    if !suffixes.iter().any(|s| s == "_english") {
        suffixes.push("_english".into());
    }
    let localized = |role: &str| {
        for suffix in &suffixes {
            for hash in &hashes {
                let file = dir.join(hash).join(format!("library_{role}{suffix}.jpg"));
                if fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
                    return Some(file);
                }
            }
        }
        None
    };
    let fixed = |name: &str| {
        [dir.join(name), cache.join(format!("{id}_{name}"))]
            .into_iter()
            .find(|path| path.is_file())
    };
    let cover = localized("capsule").or_else(|| fixed("library_600x900.jpg"));
    let tall = cover.is_some();
    let poster = cover
        .or_else(|| fixed("header.jpg"))
        .map(|file| Poster { file, tall });
    let hero = localized("hero")
        .or_else(|| fixed("library_hero.jpg"))
        .or_else(|| fixed("header.jpg"));
    let tile = localized("header").or_else(|| fixed("capsule_616x353.jpg"));
    (poster, Artwork { hero, tile })
}

fn installation<'a>(text: &'a str, id: &str) -> Option<&'a str> {
    static APPID: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""(?i:appid)"\s+"([^"]+)""#).unwrap());
    static INSTALL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""(?i:installdir)"\s+"([^"]+)""#).unwrap());
    if &APPID.captures(text)?[1] != id {
        return None;
    }
    let install = INSTALL.captures(text)?.get(1)?.as_str();
    if matches!(install, "." | "..") || install.contains(['/', '\\', ':', '\0']) {
        return None;
    }
    Some(install)
}

pub fn miles(exe: &Path) -> bool {
    if !super::basename(exe).eq_ignore_ascii_case("milesmorales.exe") {
        return false;
    }
    let Some(dir) = exe.parent() else {
        return false;
    };
    let Some(common) = dir.parent() else {
        return false;
    };
    let Some(apps) = common.parent() else {
        return false;
    };
    if !super::basename(common).eq_ignore_ascii_case("common")
        || !super::basename(apps).eq_ignore_ascii_case("steamapps")
    {
        return false;
    }
    let Ok(rel) = exe.strip_prefix(apps) else {
        return false;
    };
    if crate::storage::checked_child(apps, &rel.to_string_lossy()).is_err() {
        return false;
    }
    let Ok(path) = crate::storage::checked_child(apps, "appmanifest_1817190.acf") else {
        return false;
    };
    let Some(bytes) = super::read_metadata(&path, 1024 * 1024) else {
        return false;
    };
    installation(&String::from_utf8_lossy(&bytes), "1817190")
        .is_some_and(|install| key(dir) == key(&common.join(install)))
}

fn manifest(base: &Path, apps: &Path, filename: &str, language: Option<&str>) -> Option<Game> {
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""(?i:name)"\s+"([^"]+)""#).unwrap());
    static STATE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""(?i:stateflags)"\s+"([^"]+)""#).unwrap());
    static LANG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""(?i:language)"\s+"([^"]+)""#).unwrap());
    let id = filename
        .strip_prefix("appmanifest_")?
        .strip_suffix(".acf")?;
    if id.starts_with('0') || !id.bytes().all(|b| b.is_ascii_digit()) || id.parse::<u32>().is_err()
    {
        return None;
    }
    let text = read_text(&apps.join(filename))?;
    let install = installation(&text, id)?;
    let name = NAME
        .captures(&text)
        .and_then(|c| c.get(1))
        .map_or(install, |s| s.as_str());
    let dir = apps.join("common").join(install);
    if not_game(name) || !dir.exists() {
        return None;
    }
    let state_flags = STATE
        .captures(&text)
        .and_then(|c| c[1].trim().parse().ok())
        .unwrap_or(0);
    let language = if id == "292030" {
        LANG.captures(&text)
            .and_then(|c| c.get(1))
            .map(|s| s.as_str())
            .or(language)
    } else {
        None
    };
    let (poster, artwork) = artwork(base, id, language);
    let mut game = Game::new("Steam", dir, name);
    game.id = Some(id.to_owned());
    game.poster = poster;
    game.source = Source::Steam {
        steam_root: base.to_owned(),
        proton_prefix: None,
        state_flags: Some(state_flags),
        artwork: Some(artwork),
    };
    Some(game)
}

fn missing_dependencies(dir: &Path, system_dirs: &[PathBuf]) -> bool {
    static SYSTEM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(api-ms-win-|ext-ms-win-|msvcr|msvcp|vcruntime|vcomp|mfc[0-9]|atl[0-9])")
            .unwrap()
    });
    let entries = folders::entries(dir);
    if entries
        .iter()
        .any(|e| e.file && e.name.to_ascii_lowercase().ends_with(".manifest"))
    {
        return false;
    }
    let mut exes = entries
        .iter()
        .filter(|e| e.file && folders::runnable(&e.name))
        .peekable();
    if exes.peek().is_none() {
        return false;
    }
    let mut roots = vec![dir.to_owned()];
    for child in entries.iter().filter(|e| e.directory) {
        let folder = dir.join(&child.name);
        if folders::holds_game(&folder, 1, |_| true) {
            return false;
        }
        roots.push(folder);
    }
    // Hide an orphan only if every candidate EXE demonstrably lacks a DLL.
    // Missing/partial PE evidence keeps the game visible.
    exes.all(|entry| {
        let Ok(Some(mut pe)) = Pe::open(&dir.join(&entry.name)) else {
            return false;
        };
        pe.imports().is_ok_and(|imports| {
            imports.into_iter().any(|name| {
                name.ends_with(".dll")
                    && !SYSTEM.is_match(&name)
                    && !name.contains([':', '/', '\\', '\0'])
                    && !roots
                        .iter()
                        .chain(system_dirs)
                        .any(|root| root.join(&name).exists())
            })
        })
    })
}

pub(super) fn games(base: &Path, language: Option<&str>) -> Vec<Game> {
    let win = env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let mut system_dirs = vec![win.join("SysWOW64"), win.join("System32")];
    if let Some(path) = env::var_os("PATH") {
        system_dirs.extend(env::split_paths(&path).filter(|p| !p.as_os_str().is_empty()));
    }
    let mut games = vec![];
    let mut known = HashSet::new();
    for lib in libraries(base) {
        let apps = lib.join("steamapps");
        for entry in folders::entries(&apps) {
            if let Some(game) = manifest(base, &apps, &entry.name, language) {
                known.insert(key(&game.dir));
                games.push(game);
            }
        }
        let common = apps.join("common");
        for entry in folders::entries(&common) {
            if !entry.directory || not_game(&entry.name) || folders::plumbing(&entry.name) {
                continue;
            }
            let dir = common.join(&entry.name);
            let id = key(&dir);
            if known.contains(&id)
                || !folders::holds_game(&dir, 2, |_| true)
                || missing_dependencies(&dir, &system_dirs)
            {
                continue;
            }
            known.insert(id);
            let mut game = Game::new("Steam", dir, &entry.name);
            game.source = Source::Steam {
                steam_root: base.to_owned(),
                proton_prefix: None,
                state_flags: None,
                artwork: None,
            };
            games.push(game);
        }
    }
    games
}
