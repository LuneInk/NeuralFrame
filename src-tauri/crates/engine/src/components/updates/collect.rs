//! Fetch at most three repositories concurrently. Mark withdrawals only when
//! all release pages for the corresponding repository were observed.
use super::{
    http::{Http, INTERVAL, Kind, Reply, Request},
    observations::*,
    *,
};
use crate::download::{Transfer, allowed_asset};
use regex::Regex;
use std::collections::HashMap;

const INVALID_TOKEN: &str = "GitHub Token 验证失败";
const BAD_LIST: &str = "版本列表格式错误";
const BAD_PAGE: &str = "版本列表分页错误";
const OPTIONAL: &str = "可选定制包来源暂时不可用，保留上次记录。";

pub(super) fn millis() -> i64 {
    Utc::now().timestamp_millis()
}
pub(super) fn stamp(value: i64) -> Value {
    json!(
        DateTime::<Utc>::from_timestamp_millis(value)
            .map(|date| date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    )
}
pub(super) fn observed_at<'a>(snapshot: &'a Value, repo: &str) -> &'a Value {
    if snapshot["repoStates"].is_object() {
        &snapshot["repoStates"][repo]["checkedAt"]
    } else if snapshot["repos"].get(repo).is_some() {
        &snapshot["generatedAt"]
    } else {
        &Value::Null
    }
}

#[derive(Default)]
struct Budget {
    limited_until: i64,
    check_at: i64,
    quota: Value,
    invalid: bool,
}
impl Budget {
    fn available(&self) -> Result<()> {
        ensure!(!self.invalid, INVALID_TOKEN);
        ensure!(self.limited_until == 0, RATE_LIMIT);
        Ok(())
    }
    fn observe(&mut self, reply: &Reply, authenticated: bool, conditional: bool) -> Result<()> {
        if authenticated && reply.code == 401 {
            self.invalid = true;
            bail!(INVALID_TOKEN)
        }
        if let Some(q) = reply.quota() {
            let new = q["resetAt"].as_i64();
            let old = self.quota["resetAt"].as_i64();
            if new > old
                || (new == old && q["remaining"].as_i64() < self.quota["remaining"].as_i64())
            {
                self.quota = q
            }
        }
        let now = millis();
        let mut retry = reply.retry(now);
        if reply.ok() || reply.code == 304 {
            if let (Some(left), Some(reset)) = (
                reply.number("x-ratelimit-remaining"),
                reply.number("x-ratelimit-reset"),
            ) && let Some(until) = reset.checked_mul(1000).filter(|v| *v > now)
            {
                let rounds = (left / (repositories().len() as i64)).max(1);
                self.check_at = self.check_at.max(now + (until - now + rounds - 1) / rounds);
            }
        } else if retry == 0
            && reply.code == 403
            && String::from_utf8_lossy(&reply.body)
                .to_ascii_lowercase()
                .contains("rate limit")
        {
            retry = now + INTERVAL
        }
        self.limited_until = self.limited_until.max(retry);
        if !(reply.ok() || (conditional && reply.code == 304)) {
            ensure!(retry == 0, RATE_LIMIT);
            bail!("下载服务返回 HTTP {}", reply.code)
        }
        Ok(())
    }
}
struct Live<'a, H> {
    tx: &'a Transfer,
    http: &'a H,
    token: Option<&'a str>,
    budget: Mutex<Budget>,
}
impl<H: Http> Live<'_, H> {
    fn page(&self, url: String, etag: &Value) -> Result<Reply> {
        self.tx.check()?;
        self.budget.lock().unwrap().available()?;
        let req = Request::new(Kind::Api, url, 12 * 1024 * 1024).conditional(etag);
        let reply = self.http.send(req, self.token, self.tx)?;
        self.budget.lock().unwrap().observe(
            &reply,
            self.token.is_some(),
            !text(etag).is_empty(),
        )?;
        Ok(reply)
    }
    fn pages(&self, repo: &str, def: &Value, etag: &Value, batch: &mut Batch) -> Result<()> {
        static NEXT: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i)<([^>]+)>;\s*rel="next""#).unwrap());
        let base = published::endpoint(repo, 3).context(BAD_LIST)?;
        for page in 1.. {
            let response = if page == 1 {
                self.page(base.clone(), etag)?
            } else {
                self.page(format!("{base}&page={page}"), &Value::Null)?
            };
            if response.code == 304 {
                batch.reused = true;
                return Ok(());
            }
            let parsed: Value = serde_json::from_slice(&response.body).context(BAD_LIST)?;
            let fixed = def["releaseTag"].is_string();
            let items = if fixed && parsed["tag_name"] == def["releaseTag"] {
                std::slice::from_ref(&parsed)
            } else {
                parsed.as_array().context(BAD_LIST)?.as_slice()
            };
            for entry in items {
                let by_tag = def["versionTag"].is_object();
                let name = text(&entry[if by_tag { "name" } else { "tag_name" }]);
                let assets = &entry["assets"];
                ensure!(
                    !name.trim().is_empty()
                        && (by_tag
                            || assets.is_null()
                            || (assets.is_array()
                                && rows(assets)
                                    .iter()
                                    .all(|a| !text(&a["name"]).trim().is_empty()))),
                    BAD_LIST
                );
                if batch.tags.contains_key(name) {
                    batch.incomplete = true
                } else {
                    batch.insert(name, entry);
                }
            }
            let link = (!fixed)
                .then(|| NEXT.captures(response.header("link")))
                .flatten();
            let Some(link) = link else {
                if page == 1
                    && items.len() < 100
                    && let Some(s) = response.headers.get("etag").filter(|s| !s.is_empty())
                {
                    batch.etag = Some(s.clone());
                }
                return Ok(());
            };
            let url = Url::parse(&link[1]).context(BAD_PAGE)?;
            ensure!(
                url.query_pairs()
                    .find(|(key, _)| key == "page")
                    .and_then(|(_, n)| n.parse::<usize>().ok())
                    == Some(page + 1),
                BAD_PAGE
            );
        }
        unreachable!()
    }
}

#[derive(Default)]
struct Batch {
    tags: HashMap<String, usize>,
    releases: Vec<Value>,
    incomplete: bool,
    reused: bool,
    etag: Option<String>,
}
fn record_id(v: &Value) -> (&str, &str, &str) {
    (text(&v["provider"]), text(&v["tag"]), text(&v["packageId"]))
}
impl Batch {
    fn insert(&mut self, tag: &str, item: &Value) {
        if let Some(index) = self.tags.get(tag) {
            self.releases[*index] = item.clone();
        } else {
            self.tags.insert(tag.to_owned(), self.releases.len());
            self.releases.push(item.clone());
        }
    }
    fn reconcile(&self, tracked: &mut Vec<Value>, items: &[Value], packages: &[Value]) {
        let mut fresh = Vec::new();
        let active = items
            .iter()
            .filter(|e| e["stale"] != true)
            .cloned()
            .collect::<Vec<_>>();
        track_local_releases(&mut fresh, &active, packages);
        let by_key: HashMap<_, _> = fresh.iter().map(|e| (record_id(e), e)).collect();
        let seen = tracked.iter().map(record_id).collect::<HashSet<_>>();
        let added = fresh
            .iter()
            .filter(|r| !seen.contains(&record_id(r)))
            .cloned()
            .collect::<Vec<_>>();
        tracked.extend(added);
        if self.incomplete {
            return;
        }
        for row in tracked {
            let (key, tag, _) = record_id(row);
            let Some(entry) = self
                .tags
                .get(tag)
                .map(|idx| &self.releases[*idx])
                .filter(|v| {
                    v["draft"] != true
                        && v["prerelease"] != true
                        && discovery::stable(text(&v["tag_name"]))
                })
            else {
                row["withdrawn"] = json!(true);
                continue;
            };
            let mut known = release_asset_names(row);
            if let Some(current) = by_key.get(&record_id(row)) {
                for name in release_asset_names(current) {
                    if !known.contains(&name) {
                        known.push(name)
                    }
                }
                *row = (*current).clone();
                row["assetNames"] = json!(known);
                continue;
            }
            // Missing or malformed digests cannot establish asset identity.
            let repo = text(&providers()[key]["repo"]);
            let uncertain = !entry["assets"].is_array()
                || rows(&entry["assets"]).iter().any(|asset| {
                    let name = text(&asset["name"]);
                    let matches = if known.is_empty() {
                        discovery::matches(key, name)
                    } else {
                        known.iter().any(|n| n == name)
                    };
                    matches
                        && (!text(&asset["digest"])
                            .to_ascii_lowercase()
                            .strip_prefix("sha256:")
                            .is_some_and(digest_id)
                            || !allowed_asset(
                                text(&asset["browser_download_url"]),
                                repo,
                                Some(text(&entry["tag_name"])),
                                Some(name),
                            ))
                });
            if !uncertain {
                row["withdrawn"] = json!(true)
            }
        }
    }
}
fn flag(mut values: Vec<Value>, stale: bool) -> Vec<Value> {
    for value in &mut values {
        value["stale"] = json!(stale);
    }
    values
}
fn errors(keys: &[&str], message: &str) -> Vec<Value> {
    keys.iter()
        .map(|key| json!({"provider":key,"message":message}))
        .collect()
}
struct Collection<'a, H> {
    live: Live<'a, H>,
    old: &'a Value,
    history: &'a Value,
    packages: &'a [Value],
    local: HashSet<&'a str>,
    snapshot: &'a Value,
    direct: &'a Value,
}
fn newer(a: &Value, b: &Value) -> bool {
    matches!((date(a),date(b)),(Some(a),Some(b)) if a>b)
}
fn repository_error(repo: &str, source: &Value) -> &'static str {
    if source["error"] == "expired" {
        "上游版本数据已超过 24 小时，保留上次记录。"
    } else if repo == optional_repo() {
        OPTIONAL
    } else {
        match text(&source["status"]) {
            "invalid" => "公共索引中该仓库数据校验失败，保留上次记录。",
            "missing" => "公共索引缺少该仓库记录，保留上次记录。",
            _ => "上游版本数据陈旧，保留上次记录。",
        }
    }
}
impl<H: Http> Collection<'_, H> {
    fn repository(&self, repo: &str, keys: &[&str]) -> Value {
        let snapshot = self.snapshot;
        let public = snapshot.is_object();
        let states = snapshot["repoStates"].is_object();
        let state = &snapshot["repoStates"][repo];
        let at = observed_at(snapshot, repo);
        let last = &self.history[repo]["at"];
        let releases = &snapshot["repos"][repo];
        let live = &self.direct[repo];
        if live.is_object()
            && (live["coverage"] == "full"
                || !releases.is_array()
                || (states && state["status"] != "ok")
                || newer(last, at))
        {
            return live.clone();
        }
        let belongs = |v: &&Value| keys.contains(&text(&v["provider"]));
        let previous = rows(&self.old["candidates"])
            .iter()
            .filter(belongs)
            .cloned()
            .collect::<Vec<_>>();
        let mut tracked = rows(&self.old["trackedReleases"])
            .iter()
            .filter(belongs)
            .filter(|r| self.local.contains(text(&r["packageId"])))
            .cloned()
            .collect::<Vec<_>>();
        track_local_releases(&mut tracked, &previous, self.packages);
        let retain = || json!({"retained":true,"items":previous,"tracked":tracked,"errors":rows(&self.old["errors"]).iter().filter(belongs).collect::<Vec<_>>()});
        let candidates = |releases: &[Value]| {
            keys.iter()
                .flat_map(|key| discovery::candidates(releases, key))
                .collect::<Vec<_>>()
        };
        if states {
            if newer(
                last,
                if state["status"] == "ok" {
                    at
                } else {
                    &snapshot["generatedAt"]
                },
            ) {
                return retain();
            }
            let issues = || errors(keys, repository_error(repo, state));
            if state["status"] == "stale" {
                if newer(last, at) {
                    return json!({"retained":true,"items":flag(previous,true),"tracked":tracked,"errors":issues()});
                }
                return json!({"providers":keys,"coverage":"partial","repoCheckedAt":at,"completeAt":at,
                    "items":flag(candidates(rows(releases)),true),"tracked":tracked,"errors":issues()});
            }
            if matches!(text(&state["status"]), "invalid" | "missing") {
                return json!({"items":flag(previous,true),"tracked":tracked,"errors":issues()});
            }
        } else if releases.is_array() && newer(last, &snapshot["generatedAt"]) {
            return retain();
        }
        let def = &providers()[keys[0]];
        let mut batch = Batch::default();
        let mut issues = vec![];
        if public {
            if !releases.is_array() && repo == optional_repo() {
                return json!({"items":flag(previous,true),"tracked":tracked,"errors":errors(keys,OPTIONAL)});
            }
            for item in rows(releases) {
                batch.insert(
                    text(
                        &item[if def["versionTag"].is_object() {
                            "name"
                        } else {
                            "tag_name"
                        }],
                    ),
                    item,
                )
            }
        } else if let Err(e) = self
            .live
            .pages(repo, def, &self.old["etags"][repo], &mut batch)
        {
            issues = errors(keys, &e.to_string());
            if batch.releases.is_empty() {
                return json!({"items":flag(previous,true),"tracked":tracked,"errors":issues});
            }
            batch.incomplete = true;
        }
        if batch.reused {
            return json!({"providers":keys,"coverage":"full","items":flag(previous,false),"tracked":tracked,"errors":[]});
        }
        if batch.incomplete && issues.is_empty() {
            issues = errors(keys, BAD_PAGE)
        }
        let mut items = candidates(&batch.releases);
        let history = &self.old["additionHistory"];
        if batch.incomplete {
            items = partial_candidates(&items, &previous, history, keys, true)
        }
        batch.reconcile(&mut tracked, &items, self.packages);
        if live.is_object() && issues.is_empty() {
            let incoming = rows(&live["items"])
                .iter()
                .filter(|i| i["stale"] != true)
                .cloned()
                .collect::<Vec<_>>();
            let combined = partial_candidates(&incoming, &items, history, keys, false);
            track_local_releases(&mut tracked, &combined, self.packages);
            return json!({"providers":keys,"coverage":"partial","completeAt":if at.is_null(){&snapshot["generatedAt"]}else{at},"items":combined,"tracked":tracked,"errors":[]});
        }
        let mut result = json!({"providers":keys,"coverage":if batch.incomplete{"partial"}else{"full"},
           "items":items,"tracked":tracked,"errors":issues,"etag":batch.etag.filter(|_|issues.is_empty())});
        if states && at.is_string() {
            result["repoCheckedAt"] = at.clone()
        }
        result
    }
}

#[derive(Default)]
pub(super) struct Collected {
    pub index: Value,
    pub observations: Vec<Value>,
    pub retained: bool,
    pub direct: Value,
    pub cached: bool,
}
pub(super) struct Check<'a, H> {
    pub lib: &'a Library,
    pub old: &'a Value,
    pub http: &'a H,
    pub tx: &'a Transfer,
}
impl<H: Http> Check<'_, H> {
    pub fn collect(
        &self,
        snapshot: &Value,
        token: Option<&str>,
        direct: &Value,
    ) -> Result<Collected> {
        self.tx.check()?;
        let public = snapshot.is_object();
        let packages = self.lib.catalog()?;
        let packages = rows(&packages["packages"]);
        let mut checks = repository_checks(self.old, millis());
        let context = Collection {
            history: &checks,
            old: self.old,
            snapshot,
            direct,
            packages,
            local: packages.iter().map(|p| text(&p["id"])).collect(),
            live: Live {
                http: self.http,
                tx: self.tx,
                token,
                budget: Mutex::default(),
            },
        };
        let results = parallel(repositories(), |repo, keys| context.repository(repo, keys));
        self.tx.check()?;
        let budget = context.live.budget.into_inner().unwrap();
        let now = millis();
        let checked_at = stamp(now);
        let next = (now + INTERVAL)
            .max(budget.limited_until)
            .max(budget.check_at);
        let mut etags = if !public && self.old["etags"].is_object() {
            self.old["etags"].clone()
        } else {
            json!({})
        };
        let mut observations = vec![];
        let mut items = vec![];
        let mut tracked = vec![];
        let mut issues = vec![];
        let mut retained = false;
        for ((repo, _), mut record) in repositories().iter().zip(results) {
            retained |= record["retained"] == true;
            if record["etag"].is_string() {
                etags[*repo] = record["etag"].clone()
            } else if record.get("etag").is_some() {
                remove(&mut etags, repo)
            }
            remove(&mut record, "etag");
            items.extend_from_slice(rows(&record["items"]));
            tracked.extend_from_slice(rows(&record["tracked"]));
            issues.extend_from_slice(rows(&record["errors"]));
            if let Some(coverage) = record["coverage"].as_str() {
                let from_public = public && direct.get(repo).is_none();
                let at = if from_public {
                    record
                        .get("repoCheckedAt")
                        .unwrap_or(&snapshot["generatedAt"])
                } else {
                    &checked_at
                };
                let mut check = json!({"at":at,"coverage":coverage,"source":if from_public{"public"}else{"direct"}});
                if record["completeAt"].is_string() {
                    check["completeAt"] = record["completeAt"].clone()
                } else if coverage == "full" {
                    check["completeAt"] = at.clone()
                } else if let Some(prior) = checks[*repo].get("completeAt") {
                    check["completeAt"] = prior.clone()
                }
                checks[*repo] = check;
                observations.push(record)
            }
        }
        let mixed = public && entries(&checks).any(|(_, row)| row["source"] == "direct");
        let complete = repositories()
            .iter()
            .map(|(repo, _)| date(&checks[*repo]["completeAt"]))
            .min()
            .flatten();
        let mut observed = Value::Null;
        if token.is_some() && !issues.is_empty() {
            observed = json!({});
            for r in &observations {
                if r["coverage"] == "full" || rows(&r["items"]).iter().any(|i| i["stale"] != true) {
                    observed[text(&providers()[text(&r["providers"][0])]["repo"])] = r.clone()
                }
            }
        }
        let mut index = json!({"sourcesVersion":SOURCES_VERSION,"checkedAt":checked_at,"nextCheckAt":next,"candidates":items,
            "trackedReleases":tracked,"errors":issues,"etags":etags,"repositoryChecks":checks,
            "versionSource":if mixed{"mixed"}else if public{"public"}else if token.is_some(){"token"}else{"anonymous"}});
        if let Some(time) = complete {
            index["lastCompleteAt"] = stamp(time)
        }
        if budget.limited_until > 0 {
            index["apiNextCheckAt"] = json!(next)
        }
        if budget.invalid {
            index["accessProblem"] = json!("invalid")
        }
        if !budget.quota.is_null() {
            index["quota"] = budget.quota
        }
        Ok(Collected {
            index,
            observations,
            retained,
            direct: observed,
            cached: false,
        })
    }
}
