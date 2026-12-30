//! The public mirrors describe releases, not trusted download locations.
//! Construct each URL from the bundled provider and validated path segments.
//! V2 remains all-or-nothing. The V3 client can use healthy repositories
//! from a partial snapshot, while the publishing check remains strict.
mod release;
#[cfg(test)]
mod tests;
pub use super::MAX_AGE;
use crate::components::{entries, providers, rows, text};
use anyhow::{Result, anyhow, bail, ensure};
use regex::Regex;
pub use release::{asset_url, compact_release, endpoint, matches, model_path};
use serde_json::{Value, json};
use std::{collections::HashSet, fmt, sync::LazyLock};

pub const MAX_BYTES: usize = 8 * 1024 * 1024;
const FUTURE: i64 = 300_000;
const V2: &str = "Invalid public component index";
const V3: &str = "Invalid public component index v3";

#[derive(Debug)]
struct Expired(&'static str);
impl fmt::Display for Expired {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Expired {}
pub fn expired(error: &anyhow::Error) -> bool {
    error.is::<Expired>()
}
pub fn url(repository: &str, schema: u8) -> Option<String> {
    static REPO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_-]+/[a-zA-Z0-9_.-]+$").unwrap());
    if !REPO.is_match(repository) || repository.ends_with("/..") || repository.ends_with("/.") {
        return None;
    }
    let branch = match schema {
        2 => "component-index/versions-v2.json",
        3 => "component-index-v3/versions-v3.json",
        _ => return None,
    };
    Some(format!(
        "https://raw.githubusercontent.com/{repository}/{branch}"
    ))
}
fn timestamp(value: &Value, invalid: &'static str) -> Result<i64> {
    let raw = text(value);
    ensure!(!raw.is_empty() && raw.encode_utf16().count() <= 40, invalid);
    crate::history::date(value)
        .or_else(|| {
            chrono::DateTime::parse_from_rfc2822(raw)
                .ok()
                .map(|date| date.timestamp_millis())
        })
        .ok_or_else(|| anyhow!(invalid))
}
fn envelope(data: &Value, now: i64, schema: u8) -> Result<i64> {
    let invalid = if schema == 2 { V2 } else { V3 };
    ensure!(
        data["schema"] == schema && data["repos"].is_object(),
        invalid
    );
    if schema == 2 {
        ensure!(
            data["pointers"].is_object()
                && data
                    .get("unavailable")
                    .is_none_or(|name| *name == super::optional_repo()
                        && data["repos"].get(super::optional_repo()).is_none()),
            V2
        );
    } else {
        ensure!(data.get("pointers").is_none(), V3);
    }
    let generated = timestamp(&data["generatedAt"], invalid)?;
    ensure!(generated <= now.saturating_add(FUTURE), invalid);
    if generated < now.saturating_sub(MAX_AGE) {
        return Err(Expired(invalid).into());
    }
    Ok(generated)
}

type Repo = (&'static str, Vec<&'static str>);
fn repositories(schema: u8) -> &'static [Repo] {
    static ALL: LazyLock<Vec<Repo>> = LazyLock::new(|| {
        let mut list: Vec<Repo> = vec![];
        for (id, provider) in entries(providers()) {
            let repo = text(&provider["repo"]);
            if let Some((_, keys)) = list.iter_mut().find(|r| r.0 == repo) {
                keys.push(id)
            } else {
                list.push((repo, vec![id]));
            }
        }
        list
    });
    match schema {
        2 => &ALL,
        3 => super::repositories(),
        _ => &[],
    }
}

pub fn validate_v2(data: &Value, now: i64) -> Result<Value> {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?-u)^[\w.-]+(?:/[\w.-]+)*$").unwrap());
    static LFS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^version https://git-lfs\.github\.com/spec/v1\noid sha256:[a-f0-9]{64}\nsize [1-9][0-9]{0,8}$").unwrap()
    });
    envelope(data, now, 2)?;
    let mut repos = json!({});
    for (repo, keys) in repositories(2) {
        if data["unavailable"] == *repo {
            continue;
        }
        repos[*repo] = release::validate(repo, keys, &data["repos"][*repo], 2, true)?;
    }
    let model = text(&providers()["smartergamers-nr"]["repo"]);
    let tags = rows(&repos[model])
        .iter()
        .map(|r| text(&r["tag_name"]))
        .collect::<HashSet<_>>();
    for (tag, raw) in entries(&data["pointers"]) {
        let pointer = text(raw);
        ensure!(
            tags.contains(tag.as_str())
                && TAG.is_match(tag)
                && pointer.len() < 256
                && LFS.is_match(pointer),
            V2
        );
    }
    Ok(json!({"repos":repos,"pointers":data["pointers"],"generatedAt":data["generatedAt"]}))
}

fn copy_state(entry: &Value) -> Value {
    let mut state = json!({"status":entry["status"]});
    for key in ["checkedAt", "lastAttemptAt", "error"] {
        if let Some(value) = entry.get(key) {
            state[key] = value.clone();
        }
    }
    state
}
pub fn repo_entry_v3(
    repo: &str,
    entry: &Value,
    now: i64,
    generated: i64,
    reconstruct_urls: bool,
    strict: bool,
) -> Result<Value> {
    static ERROR_CODE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_.:-]{1,64}$").unwrap());
    ensure!(
        matches!(text(&entry["status"]), "ok" | "stale" | "missing"),
        V3
    );
    let latest = now.min(generated).saturating_add(FUTURE);
    if let Some(error) = entry.get("error") {
        ensure!(ERROR_CODE.is_match(text(error)), V3);
    }
    if let Some(at) = entry.get("lastAttemptAt") {
        ensure!(timestamp(at, V3)? <= latest, V3);
    }
    let mut result = copy_state(entry);
    if entry["status"] == "missing" {
        ensure!(
            entry.get("checkedAt").is_none() && entry["rows"].as_array().is_some_and(Vec::is_empty),
            V3
        );
        result["rows"] = json!([]);
    } else {
        let checked = timestamp(&entry["checkedAt"], V3)?;
        ensure!(checked <= latest, V3);
        if strict && entry["status"] == "ok" && checked < now.saturating_sub(MAX_AGE) {
            bail!("Expired repository in v3 index: {repo}");
        }
        let keys = repositories(3)
            .iter()
            .find(|r| r.0 == repo)
            .map(|r| &r.1)
            .ok_or_else(|| anyhow!("Unknown active repository: {repo}"))?;
        result["rows"] = release::validate(repo, keys, &entry["rows"], 3, reconstruct_urls)?;
    }
    Ok(result)
}

fn v3(data: &Value, now: i64, strict: bool) -> Result<Value> {
    let generated = envelope(data, now, 3)?;
    let active = repositories(3);
    if strict {
        for (name, _) in entries(&data["repos"]) {
            ensure!(
                active.iter().any(|r| r.0 == name),
                "Unexpected repository in v3 index: {name}"
            );
        }
    }
    let mut repos = json!({});
    let mut states = json!({});
    let mut current = false;
    for &(repo, _) in active {
        let Some(entry) = data["repos"].get(repo) else {
            ensure!(!strict, "Missing repository in v3 index: {repo}");
            states[repo] = json!({"status":"missing","error":"missing"});
            continue;
        };
        let mut parsed = match repo_entry_v3(repo, entry, now, generated, true, strict) {
            Err(e) if strict => return Err(e),
            Err(_) => {
                states[repo] = json!({"status":"invalid","error":"invalid"});
                continue;
            }
            Ok(entry) => entry,
        };
        let fresh =
            timestamp(&parsed["checkedAt"], V3).is_ok_and(|at| at >= now.saturating_sub(MAX_AGE));
        let mut state = copy_state(&parsed);
        if !strict && state["status"] == "ok" && !fresh {
            state["status"] = json!("stale");
            state["error"] = json!("expired");
        }
        states[repo] = state;
        if !rows(&parsed["rows"]).is_empty() {
            repos[repo] = parsed["rows"].take();
            current |= fresh;
        }
    }
    ensure!(
        repos.as_object().is_some_and(|r| !r.is_empty()),
        "No usable repositories in v3 index"
    );
    if !strict && !current {
        return Err(Expired("All repositories in the v3 index have expired").into());
    }
    Ok(json!({"schema":3,"repos":repos,"repoStates":states,"generatedAt":data["generatedAt"]}))
}
pub fn validate_v3(data: &Value, now: i64) -> Result<Value> {
    v3(data, now, true)
}
pub fn parse_v3(data: &Value, now: i64) -> Result<Value> {
    v3(data, now, false)
}
