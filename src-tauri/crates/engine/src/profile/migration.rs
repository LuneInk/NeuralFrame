//! Read-only compatibility for profiles previously migrated by Electron.
//! NeuralFrame-Native has an independent profile. Never copy, move or edit a
//! sibling profile during startup or when an existing test profile is selected.
use crate::storage::checked_child;
use serde_json::Value;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

const LEGACY: &str = "dlss5-swapper-enhanced";
const MARKER: &str = ".neuralframe-profile-migration-v1";

fn marker(profile: &Path) -> Option<Value> {
    let path = checked_child(profile, MARKER).ok()?;
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(1025).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 1024 {
        return None;
    }
    let data: Value = serde_json::from_slice(&bytes).ok()?;
    (data["from"] == LEGACY && data["pinnedVulkan"].is_boolean()).then_some(data)
}

pub fn migration_warnings(profile: &Path) -> Vec<String> {
    let Some(marker) = marker(profile) else {
        return Vec::new();
    };
    marker["skippedIndexes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let name = item["file"].as_str()?;
            let backup = item["backup"].as_str()?;
            Some(format!(
                "旧索引 {name} 格式损坏，迁移时已无损备份为 {backup}，可从原 DLL 重新导入。"
            ))
        })
        .collect()
}

fn legacy(profile: &Path) -> Option<PathBuf> {
    if profile.file_name()? != "NeuralFrame" {
        return None;
    }
    let old = checked_child(profile.parent()?, LEGACY).ok()?;
    old.is_dir().then_some(old)
}

pub fn migrated_legacy_dir(profile: &Path) -> Option<PathBuf> {
    marker(profile)?;
    legacy(profile)
}

pub fn vulkan_directory(profile: &Path) -> PathBuf {
    let current = profile.join("reshade-vulkan");
    if current.join("installs.json").exists() {
        return current;
    }
    if let Some(old) = legacy(profile)
        && marker(profile).is_some_and(|m| m["pinnedVulkan"] == true)
        && let Ok(receipt) = checked_child(&old, "reshade-vulkan/installs.json")
        && receipt.is_file()
    {
        return old.join("reshade-vulkan");
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn only_an_explicitly_migrated_stable_profile_follows_the_pinned_layer() {
        let parent = tempfile::tempdir().unwrap();
        let stable = parent.path().join("NeuralFrame");
        let native = parent.path().join("NeuralFrame-Native");
        let layer = parent.path().join(LEGACY).join("reshade-vulkan");
        fs::create_dir_all(&layer).unwrap();
        fs::write(layer.join("installs.json"), "{}").unwrap();
        let info = serde_json::json!({"from":LEGACY,"pinnedVulkan":true,"skippedIndexes":[{"file":"neural-models/index.json","backup":"index.json.corrupt-backup"},{}]});
        for profile in [&stable, &native] {
            fs::create_dir(profile).unwrap();
            fs::write(profile.join(MARKER), info.to_string()).unwrap();
            assert_eq!(migration_warnings(profile).len(), 1);
        }
        assert_eq!(vulkan_directory(&stable), layer);
        assert_eq!(vulkan_directory(&native), native.join("reshade-vulkan"));
        assert!(migrated_legacy_dir(&native).is_none());
        fs::create_dir(stable.join("reshade-vulkan")).unwrap();
        fs::write(stable.join("reshade-vulkan/installs.json"), "{}").unwrap();
        assert_eq!(vulkan_directory(&stable), stable.join("reshade-vulkan"));
        fs::write(stable.join(MARKER), format!("{info}{}", " ".repeat(1024))).unwrap();
        assert!(migration_warnings(&stable).is_empty());
        assert_eq!(
            fs::read_to_string(layer.join("installs.json")).unwrap(),
            "{}"
        );
    }
}
