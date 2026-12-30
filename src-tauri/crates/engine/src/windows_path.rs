//! Lexical path identity for Windows records shared with Electron.
//! This intentionally never opens a game, resolves a junction or contacts a
//! network share. Filesystem access still requires the separate storage checks.
use std::path::{Component, Path, PathBuf, Prefix};

pub(crate) fn resolve(path: &Path) -> PathBuf {
    let mut full = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    // GetFullPathNameW preserves a final separator. Node path.resolve
    // removes it except at drive and UNC roots. A bare \\host\share also
    // needs its final separator before generating a persistent key.
    let trailing = full
        .as_os_str()
        .as_encoded_bytes()
        .last()
        .is_some_and(|b| matches!(b, b'\\' | b'/'));
    if trailing && full.file_name().is_some() {
        return full.components().collect();
    }
    if !trailing
        && full.parent().is_none()
        && matches!(full.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(_, _)))
    {
        full.push("");
    }
    full
}

pub fn key(path: &Path) -> String {
    resolve(path)
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase()
}

/// Match absolute paths by Windows components while preserving the child's
/// original spelling for receipts and display. The root itself returns an
/// empty path. Call checked_child separately before accessing a game file.
pub fn relative_child(root: &Path, path: &Path) -> Option<PathBuf> {
    if !root.is_absolute() || !path.is_absolute() {
        return None;
    }
    let root = resolve(root);
    let path = resolve(path);
    if !Path::new(&key(&path)).starts_with(key(&root)) {
        return None;
    }
    let rel: PathBuf = path.components().skip(root.components().count()).collect();
    rel.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then_some(rel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_relative_paths_match_case_and_preserve_child_spelling() {
        let root = Path::new(r"D:\Games\游戏\.\Demo\");
        let rel = |p: &str| relative_child(root, Path::new(p));
        assert_eq!(rel("d:/games/游戏/DEMO"), Some(PathBuf::new()));
        assert_eq!(
            rel("d:/Games/游戏/OLD/../demo/Bin/Game.EXE"),
            Some(PathBuf::from(r"Bin\Game.EXE"))
        );
        for outside in [
            r"D:\Games\游戏\Demo2\Game.exe",
            r"D:\Games\游戏\Demo\..\Other\Game.exe",
            r"E:\Games\游戏\Demo\Game.exe",
            r"..\Other\Game.exe",
        ] {
            assert!(rel(outside).is_none(), "{outside}");
        }
        assert_eq!(
            relative_child(
                Path::new(r"\\Server\Share"),
                Path::new("//server/share/Game/Bin.exe")
            ),
            Some(PathBuf::from(r"Game\Bin.exe"))
        );
    }

    #[test]
    fn matches_windows_path_resolve_for_stored_hashes() {
        for (input, expected) in [
            ("D:/", r"d:\"),
            ("D:/游戏/../", r"d:\"),
            ("D:/游戏/Example/", r"d:\游戏\example"),
            (r"\\Server\Share", r"\\server\share\"),
            ("//Server/Share/", r"\\server\share\"),
            ("//Server/Share/Game/../", r"\\server\share\"),
            ("//Server/Share/游戏/", r"\\server\share\游戏"),
        ] {
            let path = Path::new(input);
            assert_eq!(key(path), expected, "{input}");
            assert_eq!(
                crate::library::preference_key(path, None),
                expected,
                "{input}"
            );
            assert_eq!(crate::components::path_key(path), expected, "{input}");
        }
    }
}
