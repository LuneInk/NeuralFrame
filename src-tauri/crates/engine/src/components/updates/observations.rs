//! Release history is keyed by provider, displayed version and variant.
//! Public snapshots and REST can assign different IDs to identical assets.
use super::*;
use crate::history::date as observed_at;
use regex::Regex;
use std::collections::HashMap;

pub fn active_metadata(index: &mut Value) {
    for field in ["candidates", "errors", "trackedReleases"] {
        if let Some(arr) = index.get_mut(field).and_then(Value::as_array_mut) {
            arr.retain(|r| active(text(&r["provider"])));
        }
    }
    if let Some(obj) = index
        .get_mut("additionHistory")
        .and_then(Value::as_object_mut)
    {
        obj.retain(|k, _| active(k));
    }
    for field in ["etags", "repositoryChecks"] {
        if let Some(v) = index.get_mut(field) {
            remove(v, RETIRED_REPO);
        }
    }
    for field in ["recentAdditions", "recentModelAdditions"] {
        if let Some(value) = index.get_mut(field) {
            let Some(items) = value["items"].as_array_mut() else {
                continue;
            };
            items.retain(|i| {
                !text(&i["repo"]).eq_ignore_ascii_case(RETIRED_REPO)
                    && !(i["component"] == "sm86"
                        && text(&i["repo"]).eq_ignore_ascii_case(optional_repo()))
            });
            if items.is_empty() {
                remove(index, field);
            }
        }
    }
}
pub fn release_asset_names(row: &Value) -> Vec<String> {
    if let Some(names) = row["assetNames"].as_array() {
        return names
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect();
    }
    row["assetName"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
        .into_iter()
        .collect()
}

fn nonempty(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}
pub fn addition_for(candidate: &Value) -> Option<(String, Value)> {
    let key = nonempty(&candidate["provider"])?;
    let provider = providers().get(key)?;
    let component = nonempty(&candidate["component"]).or_else(|| discovery::component_for(key))?;
    let repo = nonempty(&candidate["repo"]).or_else(|| nonempty(&provider["repo"]))?;
    let tag = nonempty(&candidate["tag"])?;
    let version = nonempty(&candidate["version"]).unwrap_or(tag);
    let mut item = json!({"component":component,"repo":repo,"tag":tag,"version":version});
    if let Some(name) = nonempty(&candidate["name"]) {
        item["assetName"] = json!(name);
        if let Some(url) = nonempty(&candidate["url"]) {
            item["assetUrl"] = json!(url);
        }
    }
    let variant = if matches!(key, "sm86" | "sm86-delta" | "optiscaler-presr" | "reshade") {
        String::new()
    } else {
        text(&candidate["name"]).to_lowercase()
    };
    Some((
        json!([component, repo, tag, version, variant]).to_string(),
        item,
    ))
}

pub fn previous_addition_history(index: &Value) -> Value {
    if index["additionHistory"].is_object() {
        return index["additionHistory"].clone();
    }
    let mut history = json!({});
    for (key, provider) in entries(providers()).filter(|(key, _)| active(key)) {
        let ids = rows(&index["candidates"])
            .iter()
            .filter(|c| c["provider"] == *key)
            .collect::<Vec<_>>();
        let previous = match index["sourcesVersion"].as_u64() {
            Some(SOURCES_VERSION) => true,
            Some(8) => provider["versionedTag"] != true,
            Some(7) => key != "rhi-streamline",
            Some(6) => key != "rhi-streamline" && key != "optiscaler-presr",
            _ => false,
        };
        let full = nonempty(&index["checkedAt"]).is_some()
            && !rows(&index["errors"]).iter().any(|e| e["provider"] == *key)
            && (previous || !ids.is_empty());
        if full || !ids.is_empty() {
            let seen = ids
                .into_iter()
                .filter_map(|item| addition_for(item).map(|(key, _)| key))
                .collect::<Vec<_>>();
            history[key] = json!({"full":full,"latest":false,"seen":seen});
        }
    }
    history
}

fn key_of(item: &Value) -> String {
    json!([item["provider"], item["tag"], item["name"]]).to_string()
}
pub fn partial_candidates(
    incoming: &[Value],
    previous: &[Value],
    history: &Value,
    keys: &[&str],
    stale: bool,
) -> Vec<Value> {
    let known = keys
        .iter()
        .map(|&key| {
            (
                key,
                rows(&history[key]["seen"])
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<HashSet<_>>(),
            )
        })
        .collect::<HashMap<_, _>>();
    let available = previous
        .iter()
        .filter_map(|item| addition_for(item).map(|(key, _)| key))
        .collect::<HashSet<_>>();
    // Preserve the insertion order even if REST pagination repeated an item.
    let mut positions = HashMap::new();
    let mut retained = Vec::new();
    for item in previous {
        let index = *positions.entry(key_of(item)).or_insert_with(|| {
            retained.push(None);
            retained.len() - 1
        });
        retained[index] = Some(item);
    }
    let mut fresh = vec![];
    for item in incoming {
        if let Some((release, _)) = addition_for(item)
            && !available.contains(&release)
            && known
                .get(text(&item["provider"]))
                .is_some_and(|set| set.contains(release.as_str()))
        {
            continue;
        }
        if let Some(index) = positions.get(&key_of(item)) {
            if let Some(old) = retained[*index]
                && nonempty(&old["sha256"]).is_some()
                && item["sha256"] != old["sha256"]
            {
                continue;
            }
            retained[*index] = None;
        }
        fresh.push(item.clone());
    }
    for old in retained.into_iter().flatten() {
        let mut item = old.clone();
        if stale {
            item["stale"] = json!(true);
        }
        fresh.push(item);
    }
    fresh
}
pub fn newer_than_latest(
    candidate: &Value,
    last_tag: &str,
    observed: Option<i64>,
    before_known: Option<bool>,
) -> bool {
    if let (Some(published), Some(when)) = (observed_at(&candidate["publishedAt"]), observed) {
        return published > when;
    }
    if let Some(known) = before_known {
        return known;
    }
    static NUMBERED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[vV]?[0-9]+(?:\.[0-9]+){0,3}$").unwrap());
    let tag = text(&candidate["tag"]);
    NUMBERED.is_match(tag)
        && NUMBERED.is_match(last_tag)
        && crate::library::compare_names(
            tag.trim_start_matches(['v', 'V']),
            last_tag.trim_start_matches(['v', 'V']),
            true,
        )
        .is_gt()
}
fn observe(
    old: &Value,
    history: &mut Value,
    observation: &Value,
    key: &str,
    checked_at: &str,
    fresh: &mut Vec<Value>,
) {
    static FIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-bugfix[0-9]*$").unwrap());
    let prior = &history[key];
    let coverage = text(&observation["coverage"]);
    let candidates = rows(&observation["items"])
        .iter()
        .filter(|item| item["provider"] == key && item["stale"] != true)
        .collect::<Vec<_>>();
    if coverage == "partial" && candidates.is_empty() {
        return;
    }
    let latest = prior["latest"] == true;
    let full = prior["full"] == true;
    let last_tag = nonempty(&prior["latestTag"])
        .or_else(|| {
            if !latest {
                return None;
            }
            rows(&old["candidates"])
                .iter()
                .find(|item| item["provider"] == key)
                .and_then(|item| nonempty(&item["tag"]))
        })
        .unwrap_or_default();
    let last_index = candidates
        .iter()
        .position(|c| !last_tag.is_empty() && c["tag"] == last_tag);
    let observed = [
        &prior["latestAt"],
        &old["publishedCheck"]["at"],
        &old["checkedAt"],
    ]
    .into_iter()
    .find(|value| nonempty(value).is_some())
    .and_then(observed_at);
    let mut known = HashSet::new();
    let mut seen = Vec::new();
    for item in rows(&prior["seen"]).iter().filter_map(Value::as_str) {
        if known.insert(item.to_owned()) {
            seen.push(item.to_owned());
        }
    }
    for (i, candidate) in candidates.iter().enumerate() {
        let Some((id, item)) = addition_for(candidate) else {
            continue;
        };
        if !known.insert(id.clone()) {
            continue;
        }
        seen.push(id);
        // Older releases skipped these hotfix filenames. Backfill quietly.
        if old["sourcesVersion"].as_u64().is_some_and(|v| v < 9)
            && key == "sm86"
            && FIX.is_match(text(&candidate["version"]))
            && matches!((observed_at(&candidate["publishedAt"]),observed_at(&old["checkedAt"])),(Some(p),Some(c)) if p<=c)
        {
            continue;
        }
        if full
            || latest
                && (coverage == "latest"
                    || candidate["tag"] == last_tag
                    || newer_than_latest(candidate, last_tag, observed, last_index.map(|n| i < n)))
        {
            fresh.push(item);
        }
    }
    let mut next = if prior.is_object() {
        prior.clone()
    } else {
        json!({})
    };
    next["seen"] = json!(seen);
    next["full"] = json!(full || coverage == "full");
    next["latest"] = json!(latest || coverage == "latest");
    if coverage == "latest" {
        if let Some(tag) = observation.get("tag") {
            next["latestTag"] = tag.clone();
        } else {
            remove(&mut next, "latestTag");
        }
        next["latestAt"] = json!(checked_at);
    }
    history[key] = next;
}

pub fn record_additions(
    old: &Value,
    index: &mut Value,
    observations: &Value,
    checked_at: &str,
) -> Value {
    let mut history = previous_addition_history(old);
    let baseline = history.as_object().is_some_and(|map| !map.is_empty());
    let mut fresh = vec![];
    for observation in rows(observations) {
        for key in rows(&observation["providers"])
            .iter()
            .filter_map(Value::as_str)
        {
            observe(old, &mut history, observation, key, checked_at, &mut fresh);
        }
    }
    let initial = !baseline && history.as_object().is_some_and(|map| !map.is_empty());
    index["additionHistory"] = history;
    for (field, model) in [("recentAdditions", false), ("recentModelAdditions", true)] {
        let items = fresh
            .iter()
            .filter(|row| !model || row["component"] == "dlss-nr")
            .collect::<Vec<_>>();
        if !items.is_empty() {
            index[field] = json!({"checkedAt":checked_at,"items":items});
        } else if old[field].is_object() {
            index[field] = old[field].clone();
        }
    }
    json!({"freshAdditions":fresh,"initialCheck":initial})
}

pub fn track_local_releases(tracked: &mut Vec<Value>, candidates: &[Value], packages: &[Value]) {
    let mut positions = tracked
        .iter()
        .enumerate()
        .map(|(i, row)| {
            (
                json!([row["provider"], row["tag"], row["packageId"]]).to_string(),
                i,
            )
        })
        .collect::<HashMap<_, _>>();
    for item in candidates {
        let key = text(&item["provider"]);
        let Some(provider) = providers().get(key) else {
            continue;
        };
        let tag = text(&item["tag"]);
        if !provider["versionTag"].is_null()
            || !provider["releaseTag"].is_null()
            || tag.is_empty()
            || item["prerelease"] == true
            || !discovery::stable(tag)
        {
            continue;
        }
        let Some(package) = cached(packages, item, false) else {
            continue;
        };
        let id = json!([key, tag, package["id"]]).to_string();
        let i = *positions.entry(id).or_insert_with(|| {
            tracked.push(Value::Null);
            tracked.len() - 1
        });
        let previous = &tracked[i];
        let mut names = release_asset_names(previous);
        let name = text(&item["name"]);
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
        tracked[i] = json!({"provider":key,"component":item["component"],"tag":tag,"packageId":package["id"],
            "assetNames":names,"withdrawn":previous["withdrawn"]==true});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Value {
        json!({"provider":"mfg","component":"mfg","tag":tag,"name":"renodx-mfgunlock.addon64","sha256":"known"})
    }

    #[test]
    fn partial_pages_never_reinstate_withdrawals_or_override_known_bytes() {
        let withdrawn = release("v1.0");
        let (key, _) = addition_for(&withdrawn).unwrap();
        let history = json!({"mfg":{"seen":[key]}});
        let mut reuploaded = release("v1.1");
        reuploaded["sha256"] = json!("replacement");
        let result = partial_candidates(
            &[release("v1.2"), reuploaded, withdrawn],
            &[release("v1.1")],
            &history,
            &["mfg"],
            true,
        );
        assert_eq!(result.len(), 2);
        assert_eq!(result[0], release("v1.2"));
        assert_eq!(result[1]["sha256"], "known");
        assert_eq!(result[1]["stale"], true);
    }

    #[test]
    fn latest_then_full_reports_only_newer_versions_and_keeps_seen_history() {
        let mut latest = json!({});
        let result = record_additions(
            &json!({}),
            &mut latest,
            &json!([{"providers":["mfg"],"coverage":"latest","tag":"v1.9","items":[release("v1.9")]}]),
            "2026-01-01T00:00:00Z",
        );
        assert_eq!(result, json!({"initialCheck":true,"freshAdditions":[]}));
        let mut full = json!({});
        let result = record_additions(
            &latest,
            &mut full,
            &json!([{"providers":["mfg"],"coverage":"full","items":[release("v1.10"),release("v1.0")]}]),
            "2026-01-02T00:00:00Z",
        );
        assert_eq!(rows(&result["freshAdditions"]).len(), 1);
        assert_eq!(result["freshAdditions"][0]["tag"], "v1.10");
        assert_eq!(rows(&full["additionHistory"]["mfg"]["seen"]).len(), 3);
        assert_eq!(full["additionHistory"]["mfg"]["full"], true);
    }
}
