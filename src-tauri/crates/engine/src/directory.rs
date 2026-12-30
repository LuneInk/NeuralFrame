//! One breadth-first step for the game scanner. Keep arbitrary metadata,
//! textures, and sound files out of the JS heap. The calling scan chooses
//! the next directories after inspecting Xbox manifests and renderer evidence.
use std::{fs, io, path::Path};

#[derive(Default, Debug)]
pub struct Listing {
    pub folders: Vec<String>,
    pub files: Vec<String>,
}

fn relevant(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    [
        "exe", "dll", "asi", "addon", "addon32", "addon64", "bin", "rar", "iso", "zip", "config",
    ]
    .iter()
    .any(|kind| ext.eq_ignore_ascii_case(kind))
        || (ext.len() > 4
            && ext.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("part"))
            && ext[4..].bytes().all(|b| b.is_ascii_digit()))
}

pub fn game_entries(dir: &Path) -> io::Result<Listing> {
    let mut result = Listing::default();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if !kind.is_dir() && !kind.is_file() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if kind.is_file() && !relevant(&name) {
            continue;
        }
        // NTFS junctions and cloud placeholders are reparse points even when
        // an enumerator reports a directory/file. Do not follow them here.
        if crate::storage::is_redirect(&entry.metadata()?) {
            continue;
        }
        if kind.is_dir() {
            result.folders.push(name);
        } else {
            result.files.push(name);
        }
    }
    result.folders.sort_unstable();
    result.files.sort_unstable();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_mixed_case_runtime_names_and_skips_assets() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir(dir.join("Content")).unwrap();
        fs::create_dir(dir.join("Win64")).unwrap();
        for name in [
            "游戏.ExE",
            "a.asi",
            "a.dds",
            "empty",
            "x.Addon64",
            "patch.PART12",
            "old.part0a",
            "x.config",
            "a.ddl",
            "movie.电影",
        ] {
            fs::write(dir.join(name), []).unwrap();
        }
        let result = game_entries(dir).unwrap();
        assert_eq!(result.folders, ["Content", "Win64"]);
        assert_eq!(
            result.files,
            ["a.asi", "patch.PART12", "x.Addon64", "x.config", "游戏.ExE"]
        );
        for i in 0..50_000 {
            assert!(!relevant(&format!("clip{i}.OGG")));
        }
    }
}
