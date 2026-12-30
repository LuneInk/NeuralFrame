use super::{Value, any, compare_versions, json, rows, text, truthy};
use std::collections::HashSet;

pub fn can_target_file_row(row: &Value) -> bool {
    truthy(&row["present"])
        && truthy(&row["selectionTarget"])
        && !any(row, &["featureMismatch", "externalOwner"])
}

fn key(row: &Value) -> Option<String> {
    let bits = row["bitness"].as_u64().filter(|b| matches!(b, 32 | 64))?;
    Some(format!("{}/{bits}", text(&row["name"]).to_lowercase()))
}

#[derive(Default)]
pub(super) struct Targets {
    all: HashSet<String>,
    native: HashSet<String>,
}

impl Targets {
    pub fn collect(input: &Value) -> Self {
        let mut sets = Self::default();
        for row in rows(&input["rows"])
            .iter()
            .filter(|row| can_target_file_row(row))
        {
            let Some(key) = key(row) else { continue };
            if truthy(&row["nativeRuntimeTarget"]) {
                sets.native.insert(key.clone());
            }
            sets.all.insert(key);
        }
        sets
    }

    pub fn allows(&self, keys: &[String], native_only: bool) -> bool {
        let allowed = if native_only { &self.native } else { &self.all };
        keys.iter().any(|key| allowed.contains(key))
    }
}

pub fn option_targets_row(option: &Value, row: &Value) -> bool {
    can_target_file_row(row)
        && (!truthy(&option["nativeOnly"]) || truthy(&row["nativeRuntimeTarget"]))
        && key(row).is_some_and(|key| rows(&option["targetKeys"]).iter().any(|k| k == &key))
}

pub fn installed_component_info(input: &Value, options: &[Value], native_only: bool) -> Value {
    let names = rows(&input["library"]["definitions"][text(&input["component"])]["files"])
        .iter()
        .map(|v| text(v).to_lowercase())
        .collect::<HashSet<_>>();
    let mut matching = Vec::new();
    let mut versions = Vec::new();
    let mut hashes = Vec::new();
    let mut primary = None;
    for row in rows(&input["rows"]) {
        if !can_target_file_row(row) || native_only && !truthy(&row["nativeRuntimeTarget"]) {
            continue;
        }
        let applies = if options.is_empty() {
            names.contains(&text(&row["name"]).to_lowercase())
        } else {
            options.iter().any(|o| option_targets_row(o, row))
        };
        if !applies {
            continue;
        }
        matching.push(row);
        let version = text(&row["version"]);
        if !version.is_empty() && !versions.contains(&version) {
            versions.push(version);
            if primary.is_none_or(|v| compare_versions(version, v).is_gt()) {
                primary = Some(version)
            }
        }
        let hash = text(&row["sha256"]).to_ascii_lowercase();
        if !hash.is_empty() && !hashes.contains(&hash) {
            hashes.push(hash)
        }
    }
    if primary.is_none() && !hashes.is_empty() {
        primary = options
            .iter()
            .find(|o| {
                o["cached"] == true
                    && rows(&o["files"])
                        .iter()
                        .any(|f| hashes.contains(&text(&f["sha256"]).to_ascii_lowercase()))
            })
            .and_then(|o| o["version"].as_str());
    }
    let label = if versions.is_empty() {
        json!(primary)
    } else {
        json!(versions.join(" / "))
    };
    json!({"present":!matching.is_empty(),"rows":matching,"versions":versions,"hashes":hashes,"version":primary,"label":label})
}

fn hash_matches(file: &Value, row: &Value) -> bool {
    let hash = text(&file["sha256"]);
    !hash.is_empty() && hash.eq_ignore_ascii_case(text(&row["sha256"]))
}

pub fn option_matches_installed(option: &Value, installed: &Value) -> bool {
    if option.is_null() || installed["present"] != true {
        return false;
    }
    let mut matched = false;
    let local = rows(&option["files"]);
    let packed = rows(&option["pack"]["files"]);
    for row in rows(&installed["rows"])
        .iter()
        .filter(|r| option_targets_row(option, r))
    {
        let name = text(&row["name"]);
        let same = if option["cached"] == true && !local.is_empty() {
            local
                .iter()
                .find(|f| {
                    text(&f["rel"]).eq_ignore_ascii_case(name) && f["bitness"] == row["bitness"]
                })
                .is_some_and(|f| hash_matches(f, row))
        } else if !packed.is_empty() {
            packed.iter().any(|f| {
                text(&f["path"])
                    .rsplit(['\\', '/'])
                    .next()
                    .is_some_and(|file| file.eq_ignore_ascii_case(name))
                    && hash_matches(f, row)
            })
        } else {
            !name.is_empty()
                && text(&option["candidate"]["name"]).eq_ignore_ascii_case(name)
                && hash_matches(option, row)
        };
        if !same {
            return false;
        }
        matched = true;
    }
    matched
}
