//! Lookup by verified store identity or exact title, never a substring.
use icu_normalizer::ComposingNormalizer;
use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};

#[derive(Deserialize)]
struct Entry {
    keys: Vec<String>,
    names: Vec<String>,
    #[serde(default, rename = "storeOnly")]
    store_only: bool,
}

#[derive(Deserialize, Default)]
struct Catalog {
    entries: Vec<Entry>,
}

static NAMES: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../../src/core/game-search-names.json"
    ))
    .unwrap_or_default()
});

type Index = HashMap<String, Option<usize>>;

fn add(map: &mut Index, key: String, index: usize) {
    if key.is_empty() {
        return;
    }
    let entry = map.entry(key).or_insert(Some(index));
    if *entry != Some(index) {
        *entry = None;
    }
}

static STORES: LazyLock<Index> = LazyLock::new(|| {
    let mut map = Index::new();
    for (i, entry) in NAMES.entries.iter().enumerate() {
        for id in &entry.keys {
            add(&mut map, id.clone(), i);
        }
    }
    map
});

static TITLES: LazyLock<Index> = LazyLock::new(|| {
    let mut map = Index::new();
    for (i, entry) in NAMES.entries.iter().enumerate() {
        if entry.store_only {
            continue;
        }
        for name in &entry.names {
            add(&mut map, normalize(name), i);
        }
    }
    map
});

pub fn normalize(name: &str) -> String {
    let text = name.replace(['™', '®'], "");
    ComposingNormalizer::new_nfkc()
        .normalize(&text)
        .split(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn names(id: Option<usize>) -> &'static [String] {
    id.map(|i| NAMES.entries[i].names.as_slice())
        .unwrap_or_default()
}

pub fn verified_title(name: &str) -> &'static [String] {
    names(TITLES.get(&normalize(name)).copied().flatten())
}

pub fn executable_title(game: &str, product: &str, exe: &str) -> Option<String> {
    static SUFFIX: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)(?:-Win64-Shipping)?\.exe$").unwrap());
    let title = normalize(product);
    if title.is_empty() || title.encode_utf16().count() > 160 || exe.is_empty() {
        return None;
    }
    let filename = exe.rsplit(['/', '\\']).next()?;
    let stem = normalize(&SUFFIX.replace(filename, ""));
    let compact = |text: &str| text.replace([' ', ':', '_', '-'], "");
    let id = compact(&title);
    (title == normalize(game) || (id.encode_utf16().count() >= 5 && id == compact(&stem)))
        .then_some(title)
}

pub fn search(
    launcher: &str,
    id: &str,
    name: &str,
    epic_slug: &str,
    manifest_title: bool,
) -> &'static [String] {
    match launcher {
        "Steam" | "Xbox" | "GOG" if !id.is_empty() => {
            let key = format!("{}:{}", launcher.to_ascii_lowercase(), id.to_lowercase());
            names(STORES.get(&key).copied().flatten())
        }
        "Epic Games" if !epic_slug.is_empty() || manifest_title => {
            let slug = format!("epic:{}", normalize(epic_slug));
            let by_id = STORES.get(&slug).copied().flatten();
            let by_title = if manifest_title {
                TITLES.get(&normalize(name)).copied().flatten()
            } else {
                None
            };
            if by_id.is_some() && by_title.is_some() && by_id != by_title {
                return &[];
            }
            names(by_id.or(by_title))
        }
        "NetEase Games" => {
            let title = normalize(name);
            verified_title(if title == "once human global" {
                "once human"
            } else {
                &title
            })
        }
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn title_and_store_identity_do_not_guess_from_partial_matches() {
        assert!(!NAMES.entries.is_empty());
        assert_eq!(normalize("  Ｓｉｌｖｅｒ®\t Palace™"), "silver palace");
        assert_eq!(
            verified_title("Silver Palace"),
            ["白银之城", "Silver Palace"]
        );
        assert!(verified_title("Silver Palace Launcher").is_empty());
        assert!(search("Steam", "not-a-game", "Silver Palace", "", false).is_empty());
        assert_eq!(
            search("Epic Games", "", "", "silver-palace-9c18fb", false),
            ["白银之城", "Silver Palace"]
        );
        assert!(
            search(
                "Epic Games",
                "",
                "Azur Promilia",
                "silver-palace-9c18fb",
                true
            )
            .is_empty()
        );
    }
}
