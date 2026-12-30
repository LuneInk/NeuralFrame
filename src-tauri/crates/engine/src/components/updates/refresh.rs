//! Prefer the shared feed unless authenticated. REST cooldowns do not block
//! scheduled publications, and older snapshots never roll back live data.
use super::{access::Credentials, collect::*, http::*, *};
use crate::download::Transfer;

fn object_fields(to: &mut Value, from: Value) {
    if let Value::Object(fields) = from {
        to.as_object_mut().unwrap().extend(fields)
    }
}
fn set(to: &mut Value, key: &str, value: &Value) {
    if value.is_null() {
        remove(to, key)
    } else {
        to[key] = value.clone()
    }
}
fn next(index: &Value, field: &str, default: i64) -> i64 {
    index[field].as_i64().filter(|v| *v != 0).unwrap_or(default)
}
fn apply_source(index: &mut Value, url: &str, schema: u8, fallback: Option<&str>) {
    index["indexSchema"] = json!(schema);
    index["indexUrl"] = json!(url);
    if let Some(reason) = fallback.filter(|_| schema == 2) {
        index["indexFallbackFrom"] = json!(3);
        index["indexFallbackReason"] = json!(reason)
    } else {
        remove(index, "indexFallbackFrom");
        remove(index, "indexFallbackReason");
    }
}
#[derive(Default)]
struct Feed {
    attempted: bool,
    problem: Value,
    repo_expired: bool,
}
impl Feed {
    fn failed(&mut self, reason: &str, repo_only: bool) {
        if self.problem.is_null() || (self.problem == "unavailable" && reason != "unavailable") {
            self.problem = json!(reason);
            self.repo_expired = reason == "expired" && repo_only;
        }
    }
    fn annotate(&self, index: &mut Value) {
        if self.attempted {
            index["indexCheckedAt"] = json!(millis());
            set(index, "indexProblem", &self.problem);
        }
    }
}
fn parse_snapshot(reply: &Reply, schema: u8) -> Result<Value> {
    let data = serde_json::from_slice(&reply.body)?;
    if schema == 3 {
        published::parse_v3(&data, millis())
    } else {
        published::validate_v2(&data, millis())
    }
}

impl<H: Http> Check<'_, H> {
    fn public(
        &self,
        feed: &mut Feed,
        repository: &str,
        direct: &Value,
    ) -> Result<Option<Collected>> {
        if feed.attempted {
            return Ok(None);
        }
        feed.attempted = true;
        let old = self.old;
        let mut fallback = None;
        for schema in [3, 2] {
            self.tx.check()?;
            let Some(url) = published::url(repository, schema) else {
                continue;
            };
            let now = millis();
            let can_reuse = direct.is_null()
                && old["versionSource"] == "public"
                && old["sourcesVersion"] == SOURCES_VERSION
                && rows(&old["errors"]).is_empty()
                && !text(&old["indexEtag"]).is_empty()
                && old["indexEtagUrl"] == url
                && date(&old["indexGeneratedAt"])
                    .is_some_and(|at| (-INTERVAL..MAX_AGE).contains(&(now - at)))
                && expired(old, now).is_empty();
            let mut req = Request::new(Kind::Feed, &url, published::MAX_BYTES);
            if can_reuse {
                req = req.conditional(&old["indexEtag"])
            }
            let reply = match self.http.send(req, None, self.tx) {
                Ok(reply) => reply,
                Err(e) => {
                    self.tx.check()?;
                    let problem = if e.to_string() == TOO_LARGE {
                        "invalid"
                    } else {
                        "unavailable"
                    };
                    feed.failed(problem, false);
                    fallback = Some(problem);
                    continue;
                }
            };
            if can_reuse && reply.code == 304 {
                let now = millis();
                let too_old =
                    date(&old["indexGeneratedAt"]).is_some_and(|time| now - time > MAX_AGE);
                let stale = !expired(old, now).is_empty();
                if too_old || stale {
                    feed.failed("expired", !too_old && stale);
                    fallback = Some("expired");
                    continue;
                }
                let mut index = old.clone();
                index["checkedAt"] = stamp(now);
                index["nextCheckAt"] = json!(now + INTERVAL);
                index["indexEtagUrl"] = json!(url);
                apply_source(&mut index, &url, schema, fallback);
                return Ok(Some(Collected {
                    index,
                    ..Default::default()
                }));
            }
            if !reply.ok() {
                feed.failed("unavailable", false);
                fallback = Some("unavailable");
                continue;
            }
            let snapshot = match parse_snapshot(&reply, schema) {
                Ok(snapshot) => snapshot,
                Err(err) => {
                    let reason = if published::expired(&err) {
                        "expired"
                    } else {
                        "invalid"
                    };
                    feed.failed(reason, false);
                    fallback = Some(reason);
                    continue;
                }
            };
            let checks = repository_checks(old, millis());
            let newer=repositories().iter().all(|(repo,_)|{
                matches!((date(&checks[*repo]["completeAt"]),date(observed_at(&snapshot,repo))),(Some(a),Some(b)) if a>b)
                    && (!snapshot["repoStates"].is_object() || snapshot["repoStates"][*repo]["status"]=="ok")
            });
            let has_live = entries(direct).next().is_some();
            if newer {
                if !rows(&old["errors"]).is_empty() || has_live {
                    return Ok(None);
                }
                let mut index = old.clone();
                index["nextCheckAt"] = json!(millis() + INTERVAL);
                return Ok(Some(Collected {
                    index,
                    cached: true,
                    ..Default::default()
                }));
            }
            let mut result = self.collect(&snapshot, None, direct)?;
            let index = &mut result.index;
            index["indexGeneratedAt"] = snapshot["generatedAt"].clone();
            apply_source(index, &url, schema, fallback);
            let etag = reply.header("etag");
            if !result.retained
                && !has_live
                && rows(&index["errors"]).is_empty()
                && (1..=256).contains(&etag.len())
            {
                index["indexEtag"] = json!(etag);
                index["indexEtagUrl"] = json!(url);
            } else {
                remove(index, "indexEtag");
                remove(index, "indexEtagUrl");
            }
            return Ok(Some(result));
        }
        if feed.problem.is_null() {
            feed.failed("unavailable", false)
        }
        Ok(None)
    }
    fn view(&self, index: &Value) -> Result<Value> {
        let catalog = self.lib.catalog()?;
        let mut result = annotate(
            self.lib,
            index,
            rows(&catalog["packages"]),
            &Index::read(&self.lib.profile),
            false,
            true,
        );
        result["ok"] = json!(true);
        Ok(result)
    }
    fn store(&self, index: &Value) -> Result<()> {
        self.tx.check()?;
        write_json(&safe(&self.lib.root, "updates.json")?, index)
    }
    fn save(&self, mut collected: Collected) -> Result<Value> {
        let index = &mut collected.index;
        let time = text(&index["checkedAt"]).to_owned();
        let outcome = observations::record_additions(
            self.old,
            index,
            &Value::Array(collected.observations),
            &time,
        );
        self.store(index)?;
        let mut response = self.view(index)?;
        object_fields(&mut response, outcome);
        if collected.cached {
            response["cached"] = json!(true)
        }
        Ok(response)
    }
    fn cached(&self, index: &Value) -> Result<Value> {
        let mut response = self.view(index)?;
        response["cached"] = json!(true);
        response["freshAdditions"] = json!([]);
        Ok(response)
    }
    fn shared(
        &self,
        feed: &mut Feed,
        repo: Option<&str>,
        access: &Credentials,
        prior: Option<&Collected>,
    ) -> Result<Option<Value>> {
        let Some(repo) = repo else { return Ok(None) };
        let direct = prior.map_or(&Value::Null, |d| &d.direct);
        let mut result = match self.public(feed, repo, direct) {
            Ok(Some(result)) => result,
            Ok(None) => return Ok(None),
            Err(_) => {
                self.tx.check()?;
                feed.failed("unavailable", false);
                return Ok(None);
            }
        };
        let index = &mut result.index;
        set(index, "accessRevision", &access.revision);
        index["indexCheckedAt"] = json!(millis());
        remove(index, "indexUnavailable");
        remove(index, "indexProblem");
        let old = prior.map(|p| &p.index).unwrap_or(&Value::Null);
        if access.locked {
            index["accessProblem"] = json!("locked")
        } else {
            set(index, "accessProblem", &old["accessProblem"])
        }
        let api = if old["apiNextCheckAt"].as_i64().is_some_and(|v| v != 0) {
            &old["apiNextCheckAt"]
        } else {
            &old["nextCheckAt"]
        };
        set(index, "apiNextCheckAt", api);
        set(index, "quota", &old["quota"]);
        self.save(result).map(Some)
    }
    fn run(&self, repository: Option<&str>, manual: bool, access: &Credentials) -> Result<Value> {
        self.tx.check()?;
        let old = self.old;
        let same = old["accessRevision"] == access.revision;
        let wait = if same {
            old["nextCheckAt"]
                .as_i64()
                .unwrap_or_else(|| date(&old["checkedAt"]).map_or(0, |t| t + INTERVAL))
        } else {
            0
        };
        let now = millis();
        let throttled = now < wait;
        let paused = same && now < next(old, "apiNextCheckAt", wait);
        let repo = repository.filter(|s| {
            published::url(s, 3).is_some()
                && (!throttled
                    || old["indexCheckedAt"]
                        .as_i64()
                        .is_none_or(|t| t == 0 || now.saturating_sub(t) >= INTERVAL))
        });
        let token = access.token.as_deref();
        let supplemental = |index: &Value| {
            let page = &index["publishedCheck"];
            let interval = if page["checked"].as_u64().is_some_and(|n| n > 0) {
                INTERVAL
            } else {
                60_000
            };
            manual
                && rows(&index["errors"])
                    .iter()
                    .any(|e| e["message"] == RATE_LIMIT)
                && date(&page["at"]).is_none_or(|t| millis() - t >= interval)
        };
        let cached = || -> Result<Value> {
            let mut result = self.cached(old)?;
            result["nextCheckAt"] = json!(wait);
            Ok(result)
        };
        if throttled
            && !supplemental(old)
            && (repo.is_none() || (token.is_some() && rows(&old["errors"]).is_empty()))
        {
            return cached();
        }
        let mut feed = Feed::default();
        let mut work = Collected {
            index: old.clone(),
            ..Default::default()
        };
        if (token.is_none() || paused)
            && let Some(result) = self.shared(&mut feed, repo, access, paused.then_some(&work))?
        {
            return Ok(result);
        }
        if !throttled && !paused {
            work = self.collect(&Value::Null, token, &Value::Null)?;
            set(&mut work.index, "accessRevision", &access.revision);
            if access.locked {
                work.index["accessProblem"] = json!("locked")
            }
            if !rows(&work.index["errors"]).is_empty()
                && token.is_some()
                && let Some(result) = self.shared(&mut feed, repo, access, Some(&work))?
            {
                return Ok(result);
            }
            feed.annotate(&mut work.index);
            if !supplemental(&work.index) {
                return self.save(work);
            }
        } else if !supplemental(old) {
            if !feed.attempted {
                return cached();
            }
            let index = &mut work.index;
            feed.annotate(index);
            index["apiNextCheckAt"] = json!(next(old, "apiNextCheckAt", wait));
            if feed.repo_expired {
                remove(index, "indexProblem");
                remove(index, "indexUnavailable")
            } else if !feed.problem.is_null() {
                index["indexUnavailable"] = json!(true)
            }
            if !throttled {
                index["nextCheckAt"] = json!(millis() + INTERVAL)
            }
            self.store(index)?;
            return self.cached(index);
        }
        fallback::supplement(
            self.lib,
            &mut work.index,
            &mut work.observations,
            self.http,
            self.tx,
        )?;
        feed.annotate(&mut work.index);
        self.save(work)
    }
}

pub fn check(
    lib: &Library,
    repository: Option<&str>,
    manual: bool,
    http: &impl Http,
    tx: &Transfer,
) -> Result<Value> {
    let access = access::load(&lib.profile);
    let old = read_index(lib)?;
    let operation = Check {
        lib,
        old: &old,
        http,
        tx,
    };
    match operation.run(repository, manual, &access) {
        Err(_) if tx.cancelled() => {
            let mut response = operation.cached(&read_index(lib)?)?;
            response["cancelled"] = json!(true);
            response["message"] = json!("已取消检查，保留上次结果。");
            Ok(response)
        }
        value => value,
    }
}
