//! Read-only preflight. File evidence and title warnings remain separate so
//! a title alone cannot claim a particular anti-cheat component is present.
use crate::storage;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

fn components(dir: &Path) -> Vec<&'static str> {
    static MARKERS: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
        [
            ("Easy Anti-Cheat", r"easyanticheat|(?:^|[-_])eaclauncher"),
            ("BattlEye", r"battleye|(?:^|[-_])belauncher"),
            ("EA AntiCheat", r"eaanticheat"),
            (
                "AntiCheatExpert",
                r"^(?:anticheatexpert|ace-core\.sys|ace-base64\.dll)$",
            ),
            ("HoYoKProtect", r"^hoyokprotect\.sys$"),
        ]
        .into_iter()
        .map(|(name, pattern)| (name, Regex::new(pattern).unwrap()))
        .collect()
    });
    let mut queue = VecDeque::from([(dir.to_owned(), 0)]);
    let mut found = Vec::new();
    let mut budget = 2000;
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().take(budget).collect();
        entries.sort_by_key(|e| e.file_name());
        budget -= entries.len();
        for entry in entries {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            for (component, pattern) in &*MARKERS {
                if pattern.is_match(&name) && !found.contains(component) {
                    found.push(*component);
                }
            }
            if depth < 2
                && !matches!(name.as_str(), "_dlss5_backup" | "node_modules")
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry.metadata().is_ok_and(|m| !storage::is_redirect(&m))
            {
                queue.push_back((entry.path(), depth + 1));
            }
        }
        if budget == 0 {
            break;
        }
    }
    found
}

#[derive(Default)]
pub struct GuardChecks(HashMap<PathBuf, Vec<&'static str>>);

impl GuardChecks {
    pub fn inspect(&mut self, root: &Path, exe: Option<&Path>) -> Value {
        let mut names = Vec::new();
        let mut known = false;
        for dir in std::iter::once(root).chain(exe.and_then(Path::parent)) {
            known |= dir.iter().any(|part| {
                matches!(
                    part.to_string_lossy().to_ascii_lowercase().as_str(),
                    "arcraiders" | "arc raiders" | "arc_raiders" | "arc-raiders"
                )
            });
            for &name in self
                .0
                .entry(dir.to_owned())
                .or_insert_with(|| components(dir))
                .iter()
            {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        json!({"antiCheatWarning":known || !names.is_empty(),"antiCheatComponents":names})
    }
}

pub fn anti_cheat_details(root: &Path, exe: Option<&Path>) -> Value {
    GuardChecks::default().inspect(root, exe)
}

pub fn has_anti_cheat(root: &Path, exe: Option<&Path>) -> bool {
    anti_cheat_details(root, exe)["antiCheatWarning"] == true
}

pub fn target_issue(root: &Path, exe: Option<&Path>) -> Option<&'static str> {
    let dir = exe.and_then(Path::parent).unwrap_or(root);
    dir.ancestors()
        .take(5)
        .any(|dir| dir.join("ModOrganizer.exe").exists() && dir.join("Stock Game").exists())
        .then_some("errManagedModpack")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn titles_warn_but_only_files_name_components() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("ARC Raiders");
        fs::create_dir_all(root.join("Game/Bin/BattlEye")).unwrap();
        assert_eq!(
            anti_cheat_details(&root, None),
            json!({"antiCheatWarning":true,"antiCheatComponents":["BattlEye"]})
        );
        fs::remove_dir(root.join("Game/Bin/BattlEye")).unwrap();
        assert_eq!(
            anti_cheat_details(&root, None),
            json!({"antiCheatWarning":true,"antiCheatComponents":[]})
        );
        fs::create_dir(root.join("Stock Game")).unwrap();
        fs::write(root.join("ModOrganizer.exe"), []).unwrap();
        assert_eq!(
            target_issue(&root, Some(&root.join(r"Game\Bin\Client.exe"))),
            Some("errManagedModpack")
        );
    }
}
