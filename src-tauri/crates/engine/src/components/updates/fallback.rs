//! GitHub's public release pages can fill gaps during a REST cooldown.
//! A page covers its latest tag only, except for tag listings and the fixed
//! payload release. Missing digests cannot establish a local withdrawal.
use super::http::{Http, Kind, Reply, Request};
use super::observations::{release_asset_names, track_local_releases};
use super::*;
use crate::{
    download::{Transfer, decoded},
    library::compare_names,
};
use regex::Regex;
use std::collections::HashMap;

#[cfg(test)]
mod tests;
const MB: usize = 1024 * 1024;
struct Page {
    tag: Option<String>,
    coverage: &'static str,
    items: Vec<Value>,
}
fn page(
    http: &impl Http,
    tx: &Transfer,
    url: String,
    limit: usize,
    error: &'static str,
) -> Result<Reply> {
    tx.check()?;
    let response = http.send(Request::new(Kind::Page, url, limit), None, tx)?;
    ensure!(response.ok(), error);
    ensure!(response.body.len() <= limit, http::TOO_LARGE);
    Ok(response)
}
fn tag_history(repo: &str, provider: &str, http: &impl Http, tx: &Transfer) -> Result<Page> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" refs/tags/([^\s^]+)\n").unwrap());
    let reply = page(
        http,
        tx,
        format!("https://github.com/{repo}.git/info/refs?service=git-upload-pack"),
        2 * MB,
        "无法读取上游版本标签",
    )?;
    let body = String::from_utf8_lossy(&reply.body);
    let tags = TAG
        .captures_iter(&body)
        .map(|cap| json!({"name":&cap[1]}))
        .collect::<Vec<_>>();
    let mut items = discovery::candidates(&tags, provider);
    ensure!(!items.is_empty(), "无法识别上游版本标签");
    items.sort_by(|a, b| compare_names(text(&b["version"]), text(&a["version"]), true));
    Ok(Page {
        tag: None,
        coverage: "full",
        items,
    })
}
fn page_tag(repo: &str, fixed: Option<&str>, http: &impl Http, tx: &Transfer) -> Result<String> {
    static CANONICAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)<meta\b[^>]*\bproperty="og:url"[^>]*\bcontent="([^"]+)""#).unwrap()
    });
    let site = format!("https://github.com/{repo}");
    let prefix = format!("{site}/releases/tag/");
    let address = fixed.map_or_else(
        || format!("{site}/releases/latest"),
        |tag| format!("{prefix}{tag}"),
    );
    let page = page(http, tx, address, 5 * MB, "无法读取最新正式版")?;
    let html = String::from_utf8_lossy(&page.body);
    let head = html.split("</head>").next().unwrap_or_default();
    let address = if let Some(canonical) = CANONICAL.captures(head) {
        Url::parse(&site)?.join(&canonical[1])?.to_string()
    } else {
        page.url
    };
    let tag = address
        .strip_prefix(&prefix)
        .and_then(decoded)
        .ok_or_else(|| anyhow!("无法识别正式版标签"))?;
    ensure!(
        discovery::valid_tag(&tag) && fixed.map_or_else(|| discovery::stable(&tag), |f| f == tag),
        "无效的正式版标签"
    );
    Ok(tag)
}

fn assets(
    repo: &str,
    keys: &[&str],
    tag: &str,
    previous: &[Value],
    http: &impl Http,
    tx: &Transfer,
) -> Result<Vec<Value>> {
    static ENTRY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<li\b[^>]*>.*?</li>").unwrap());
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)<a\b[^>]*\bhref="([^"]+)""#).unwrap());
    static HASH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)\bvalue="sha256:([a-f0-9]{64})""#).unwrap());
    let tag = discovery::encoded(tag);
    let response = page(
        http,
        tx,
        format!("https://github.com/{repo}/releases/expanded_assets/{tag}"),
        2 * MB,
        "无法读取发布文件",
    )?;
    let html = String::from_utf8_lossy(&response.body);
    let archive = format!("/{repo}/archive/refs/tags/{tag}");
    let prefix = format!("/{repo}/releases/download/{tag}/");
    let mut matched = false;
    let mut assets = vec![];
    for entry in ENTRY.find_iter(&html).map(|m| m.as_str()) {
        tx.check()?;
        let Some(link) = LINK.captures(entry) else {
            continue;
        };
        let href = &link[1];
        if matches!(href.strip_prefix(&archive), Some(".zip" | ".tar.gz")) {
            matched = true;
        }
        if !href.starts_with(&prefix) {
            continue;
        }
        matched = true;
        let name = href
            .rsplit('/')
            .next()
            .and_then(decoded)
            .ok_or_else(|| anyhow!("无法识别发布文件列表"))?;
        if !keys.iter().any(|key| discovery::matches(key, &name)) {
            continue;
        }
        let hash = HASH.captures(entry).map(|cap| cap[1].to_ascii_lowercase());
        let url = format!("https://github.com{href}");
        let mut size = 0;
        if let Some(sha) = &hash {
            size = previous
                .iter()
                .find(|c| c["url"] == url && c["sha256"] == *sha)
                .and_then(|r| r["size"].as_u64())
                .unwrap_or_default();
            if size == 0 {
                let head = http.send(Request::new(Kind::Head, &url, 0), None, tx)?;
                if head.ok() {
                    size = head.number("content-length").unwrap_or_default() as u64;
                }
            }
        }
        assets.push(
            json!({"id":name,"name":name,"browser_download_url":url,"size":size,
            "digest":hash.map(|s|format!("sha256:{s}"))}),
        );
    }
    ensure!(matched, "无法识别发布文件列表");
    Ok(assets)
}
fn published_release(
    repo: &str,
    keys: &[&str],
    previous: &[Value],
    http: &impl Http,
    tx: &Transfer,
) -> Result<Page> {
    if let Some(key) = keys
        .iter()
        .find(|key| providers()[**key]["versionTag"].is_object())
    {
        return tag_history(repo, key, http, tx);
    }
    let fixed = providers()[keys[0]]["releaseTag"].as_str();
    let tag = page_tag(repo, fixed, http, tx)?;
    let assets = assets(repo, keys, &tag, previous, http, tx)?;
    let release = json!({"id":tag,"tag_name":tag,"assets":assets});
    let mut items = keys
        .iter()
        .flat_map(|key| discovery::candidates(std::slice::from_ref(&release), key))
        .collect::<Vec<_>>();
    for item in &mut items {
        if let Some(old) = previous.iter().find(|c| {
            ["provider", "url", "sha256"]
                .iter()
                .all(|field| c[*field] == item[*field])
        }) {
            for field in ["id", "publishedAt"] {
                if let Some(value) = old.get(field) {
                    item[field] = value.clone();
                } else {
                    remove(item, field);
                }
            }
        }
    }
    Ok(Page {
        tag: Some(tag),
        coverage: if fixed.is_some() { "full" } else { "latest" },
        items,
    })
}

fn identity(row: &Value) -> String {
    json!([row["provider"], row["tag"], row["packageId"]]).to_string()
}
fn covered(row: &Value, keys: &[&str], page: &Page) -> bool {
    keys.contains(&text(&row["provider"]))
        && (page.coverage == "full" || page.tag.as_ref().is_some_and(|tag| row["tag"] == *tag))
}
fn withdrawals(tracked: &mut Vec<Value>, keys: &[&str], page: &Page, packages: &[Value]) {
    let mut confirmed = vec![];
    track_local_releases(&mut confirmed, &page.items, packages);
    let ids = confirmed.iter().map(identity).collect::<HashSet<_>>();
    let mut positions = HashMap::new();
    for (i, row) in tracked.iter_mut().enumerate() {
        let id = identity(row);
        let active = ids.contains(&id);
        positions.insert(id, i);
        if active || !covered(row, keys, page) {
            continue;
        }
        let names = release_asset_names(row);
        if !page.items.iter().any(|item| {
            item["provider"] == row["provider"]
                && item["tag"] == row["tag"]
                && text(&item["sha256"]).is_empty()
                && names.iter().any(|name| item["name"] == *name)
        }) {
            row["withdrawn"] = json!(true);
        }
    }
    for row in confirmed {
        if let Some(i) = positions.get(&identity(&row)) {
            tracked[*i] = row;
        } else {
            tracked.push(row);
        }
    }
}
pub fn supplement(
    lib: &Library,
    index: &mut Value,
    observations: &mut Vec<Value>,
    http: &impl Http,
    tx: &Transfer,
) -> Result<()> {
    tx.check()?;
    let repos = {
        let limited = rows(&index["errors"])
            .iter()
            .filter(|r| r["message"] == RATE_LIMIT)
            .map(|r| text(&r["provider"]))
            .collect::<HashSet<_>>();
        repositories()
            .iter()
            .filter(|(_, keys)| keys.iter().any(|k| limited.contains(k)))
            .cloned()
            .collect::<Vec<_>>()
    };
    let current = rows(&index["candidates"]);
    let pages = parallel(&repos, |repo, keys| {
        published_release(repo, keys, current, http, tx).ok()
    });
    tx.check()?;
    let catalog = lib.catalog()?;
    let packages = rows(&catalog["packages"]);
    let mut remaining = current.to_vec();
    let mut tracked = rows(&index["trackedReleases"]).to_vec();
    track_local_releases(&mut tracked, current, packages);
    let mut etags = if index["etags"].is_object() {
        index["etags"].clone()
    } else {
        json!({})
    };
    let mut fresh = vec![];
    let mut collected = vec![];
    let checked = now();
    let mut checks = repository_checks(index, Utc::now().timestamp_millis());
    for ((repo, keys), page) in repos.iter().zip(pages) {
        let Some(page) = page else { continue };
        remaining.retain(|row| !covered(row, keys, &page));
        withdrawals(&mut tracked, keys, &page, packages);
        remove(&mut etags, repo);
        let mut observation = json!({"providers":keys,"items":page.items,"coverage":page.coverage});
        if let Some(tag) = page.tag {
            observation["tag"] = json!(tag);
        }
        collected.push(observation);
        fresh.extend(page.items);
        let mut row = json!({"at":checked,"coverage":page.coverage,"source":"published"});
        if page.coverage == "full" {
            row["completeAt"] = json!(checked);
        } else if let Some(at) = checks[*repo].get("completeAt") {
            row["completeAt"] = at.clone();
        }
        checks[*repo] = row;
    }
    tx.check()?;
    fresh.extend(remaining);
    index["checkedAt"] = json!(checked);
    index["repositoryChecks"] = checks;
    index["candidates"] = Value::Array(fresh);
    index["etags"] = etags;
    index["trackedReleases"] = Value::Array(tracked);
    index["publishedCheck"] = json!({"at":checked,"checked":collected.len(),"total":repos.len()});
    observations.extend(collected);
    Ok(())
}
