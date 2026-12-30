//! Release metadata is disposable and can be refreshed. Package catalogs,
//! saved profiles and gameplay receipts are never reset to repair this cache.
pub mod observations;
pub mod published;
use super::*;
use crate::hardware::models;
use chrono::{DateTime, Utc};
use patches::Index;
pub mod access;
mod collect;
pub mod discovery;
pub mod fetch;
mod refresh;
pub use refresh::check;
mod fallback;
pub mod http;

pub(super) fn parallel<T: Send>(
    repos: &[(&'static str, Vec<&'static str>)],
    task: impl Fn(&'static str, &[&'static str]) -> T + Sync,
) -> Vec<T> {
    let work = Mutex::new(repos.iter().enumerate());
    let mut results = std::thread::scope(|scope| {
        let workers = (0..3.min(repos.len()))
            .map(|_| {
                scope.spawn(|| {
                    let mut owned = vec![];
                    loop {
                        let Some((index, (repo, keys))) = work.lock().unwrap().next() else {
                            break;
                        };
                        owned.push((index, task(repo, keys)));
                    }
                    owned
                })
            })
            .collect::<Vec<_>>();
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("metadata worker"))
            .collect::<Vec<_>>()
    });
    results.sort_unstable_by_key(|row| row.0);
    results.into_iter().map(|(_, value)| value).collect()
}

pub const SOURCES_VERSION: u64 = 9;
pub const MAX_AGE: i64 = 86_400_000;
pub const RATE_LIMIT: &str = "GitHub 请求已限流";
pub const MODEL: &str = "nvngx_dlssnr.dll";
pub const RETIRED_REPO: &str = "SmarterGamers/SmarterGamers-DLSS5-Swapper";
data!(
    model_archives,
    "../../../../../src/core/component-model-archives.json"
);

pub fn active(key: &str) -> bool {
    !matches!(key, "smartergamers-nr" | "sm86-complete")
}
pub fn optional_repo() -> &'static str {
    text(&providers()["optiscaler-presr"]["repo"])
}
pub fn repositories() -> &'static Vec<(&'static str, Vec<&'static str>)> {
    static REPOS: LazyLock<Vec<(&str, Vec<&str>)>> = LazyLock::new(|| {
        let mut repos: Vec<(&str, Vec<&str>)> = vec![];
        for (id, entry) in entries(providers()).filter(|(id, _)| active(id)) {
            let repo = text(&entry["repo"]);
            if let Some((_, ids)) = repos.iter_mut().find(|r| r.0 == repo) {
                ids.push(id);
            } else {
                repos.push((repo, vec![id]));
            }
        }
        repos
    });
    &REPOS
}
pub fn pinned_models() -> &'static [Value] {
    static MODELS: LazyLock<Vec<Value>> = LazyLock::new(|| {
        let repo = text(&providers()["rhi-nr"]["repo"]);
        entries(model_archives()).filter_map(|(version,sha)|{
            let tag=format!("dlssnr-{version}");
            let name=format!("nvngx_dlssnr_{version}.zip");
            let id=format!("rankftw-nr-{version}");
            let model=models::catalog().iter().find(|m|m["downloadId"]==id)?;
            Some(json!({"id":id,"provider":"rhi-nr","component":"dlss-nr","repo":repo,"tag":tag,"name":name,"downloadable":true,
                "url":format!("https://github.com/{repo}/releases/download/{tag}/{name}"),
                "releaseUrl":format!("https://github.com/{repo}/releases/tag/{tag}"),
                "size":model["downloadSize"],"sha256":sha,"modelSha256":model["sha256"]}))
        }).collect()
    });
    &MODELS
}
pub fn pinned_model(c: &Value) -> Option<&'static Value> {
    pinned_models()
        .iter()
        .find(|m| ["provider", "url", "sha256"].iter().all(|k| c[*k] == m[*k]))
}
fn strings(v: &Value) -> bool {
    v.is_array() && rows(v).iter().all(Value::is_string)
}
fn batch(v: &Value) -> bool {
    v["checkedAt"].is_string()
        && v["items"].is_array()
        && rows(&v["items"]).iter().all(|r| {
            ["component", "repo", "tag", "version"]
                .iter()
                .all(|k| r[*k].is_string())
                && ["assetName", "assetUrl"]
                    .iter()
                    .all(|k| r.get(*k).is_none_or(Value::is_string))
        })
}
fn valid(v: &Value) -> bool {
    v.is_object()
        && v["candidates"].is_array()
        && rows(&v["candidates"]).iter().all(|c| {
            c["id"].is_string()
                && c["provider"].is_string()
                && [
                    "component",
                    "name",
                    "tag",
                    "version",
                    "url",
                    "sha256",
                    "publishedAt",
                    "repo",
                    "releaseUrl",
                ]
                .iter()
                .all(|k| c[*k].is_null() || c[*k].is_string())
        })
        && v["errors"].is_array()
        && rows(&v["errors"])
            .iter()
            .all(|r| r["provider"].is_string() && r["message"].is_string())
        && v.get("etags")
            .is_none_or(|o| o.is_object() && entries(o).all(|(_, s)| s.is_string()))
        && ["recentAdditions", "recentModelAdditions"]
            .iter()
            .all(|k| v.get(*k).is_none_or(batch))
        && v.get("additionHistory").is_none_or(|o| {
            o.is_object()
                && entries(o).all(|(_, row)| {
                    row["full"].is_boolean()
                        && row["latest"].is_boolean()
                        && ["latestTag", "latestAt"]
                            .iter()
                            .all(|k| row.get(*k).is_none_or(Value::is_string))
                        && strings(&row["seen"])
                        && row.get("seenHashes").is_none_or(strings)
                })
        })
        && v.get("trackedReleases").is_none_or(|arr| {
            arr.is_array()
                && rows(arr).iter().all(|r| {
                    ["provider", "component", "tag", "packageId"]
                        .iter()
                        .all(|k| r[*k].is_string())
                        && r["withdrawn"].is_boolean()
                        && r.get("assetNames").is_none_or(strings)
                })
        })
}
fn empty(damaged: bool) -> Value {
    let mut result = json!({"sourcesVersion":SOURCES_VERSION,"checkedAt":null,"nextCheckAt":0,"candidates":[],"etags":{},"errors":[]});
    if damaged {
        result["errors"] =
            json!([{"provider":"cache","message":"组件更新缓存损坏，请检查更新重建版本列表。"}]);
    }
    result
}
pub fn date(v: &Value) -> Option<i64> {
    DateTime::parse_from_rfc3339(v.as_str()?)
        .ok()
        .map(|d| d.timestamp_millis())
}
pub fn repository_checks(index: &Value, now: i64) -> Value {
    let mut checks = json!({});
    if index["sourcesVersion"] != SOURCES_VERSION {
        return checks;
    }
    let valid = |time: &Value| date(time).is_some_and(|v| v <= now + 300_000);
    for &(repo, _) in repositories() {
        let row = &index["repositoryChecks"][repo];
        let at = &row["at"];
        let coverage = text(&row["coverage"]);
        if valid(at) && matches!(coverage, "full" | "partial" | "latest") {
            let mut item = json!({"at":at,"coverage":coverage});
            if coverage == "full" {
                item["completeAt"] = at.clone();
            } else if valid(&row["completeAt"]) && date(&row["completeAt"]) <= date(at) {
                item["completeAt"] = row["completeAt"].clone();
            }
            if matches!(text(&row["source"]), "public" | "direct" | "published") {
                item["source"] = row["source"].clone();
            }
            checks[repo] = item;
        } else if valid(&index["lastCompleteAt"]) {
            let time = &index["lastCompleteAt"];
            checks[repo] = json!({"at":time,"coverage":"full","completeAt":time});
        }
    }
    checks
}
fn expired(index: &Value, now: i64) -> HashSet<&'static str> {
    let mut set = HashSet::new();
    if matches!(text(&index["versionSource"]), "public" | "mixed") {
        let checks = repository_checks(index, now);
        for &(repo, _) in repositories() {
            let row = &checks[repo];
            if row.is_object()
                && (row["source"] == "public" || index["versionSource"] == "public")
                && date(&row["at"]).is_none_or(|at| now - at > MAX_AGE)
            {
                set.insert(repo);
            }
        }
    }
    set
}
pub(super) fn remove(v: &mut Value, key: &str) {
    if let Some(map) = v.as_object_mut() {
        map.shift_remove(key);
    }
}
fn current(mut index: Value) -> Value {
    observations::active_metadata(&mut index);
    if index["sourcesVersion"] == SOURCES_VERSION {
        index["repositoryChecks"] = repository_checks(&index, Utc::now().timestamp_millis());
    } else {
        if !rows(&index["errors"])
            .iter()
            .any(|e| e["message"] == RATE_LIMIT)
        {
            index["nextCheckAt"] = json!(0);
        }
        for field in ["candidates", "errors"] {
            index[field]
                .as_array_mut()
                .unwrap()
                .retain(|c| providers().get(text(&c["provider"])).is_some());
        }
        index["indexCheckedAt"] = json!(0);
        index["etags"] = json!({});
        for key in ["indexEtag", "indexEtagUrl", "indexSchema"] {
            remove(&mut index, key);
        }
    }
    index
}
pub fn read_index(lib: &Library) -> Result<Value> {
    let file = safe(&lib.root, "updates.json")?;
    let bytes = match fs::read(&file) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(empty(false)),
        Err(_) => bail!("无法读取组件更新缓存：updates.json"),
    };
    Ok(match serde_json::from_slice::<Value>(&bytes) {
        Ok(v) if valid(&v) => current(v),
        _ => empty(true),
    })
}
pub fn archive_member<'a>(pkg: &'a Value, c: &Value) -> Option<&'a Value> {
    rows(&pkg["files"]).iter().find(|f| {
        clean_name(f).ends_with(".zip") && f["sha256"] == c["sha256"] && f["size"] == c["size"]
    })
}
pub fn cached<'a>(packages: &'a [Value], c: &Value, failed: bool) -> Option<&'a Value> {
    let sha = c["sha256"].as_str().filter(|s| !s.is_empty())?;
    if failed
        && let Some(zip) = packages.iter().find(|p| {
            p["component"] == c["component"]
                && rows(&p["files"]).len() == 1
                && archive_member(p, c).is_some()
        })
    {
        return Some(zip);
    }
    if let Some(pinned) = pinned_model(c) {
        return packages.iter().find(|p| {
            p["component"] == "dlss-nr"
                && rows(&p["files"])
                    .iter()
                    .any(|f| f["rel"] == MODEL && f["sha256"] == pinned["modelSha256"])
        });
    }
    let name = text(&c["name"]).to_lowercase();
    let direct = [".dll", ".addon64", ".addon32"]
        .iter()
        .any(|ext| name.ends_with(ext));
    let mut first = None;
    for p in packages.iter().filter(|p| p["component"] == c["component"]) {
        let files = rows(&p["files"]);
        if p["archiveSha256"] == sha
            || rows(&p["releaseArchives"])
                .iter()
                .any(|r| r["sha256"] == sha)
            || (direct
                && files.len() == 1
                && clean_name(&files[0]) == name
                && files[0]["sha256"] == sha)
        {
            if files.iter().any(|f| !clean_name(f).ends_with(".zip")) {
                return Some(p);
            }
            first.get_or_insert(p);
        }
    }
    first
}
pub fn retain_archive(c: &Value, state: &Value) -> bool {
    (state["patchCheck"] == true
        || matches!(
            text(&c["provider"]),
            "rhi-sr" | "rhi-rr" | "rhi-fg" | "intel-xefg" | "feeder" | "renodx" | "multipass"
        ))
        && matches!(text(&state["assessment"]), "unsupported" | "route-version")
}
fn repo_for(c: &Value) -> &str {
    providers()[text(&c["provider"])]["repo"]
        .as_str()
        .unwrap_or_else(|| text(&c["repo"]))
}

fn public_candidate(c: &Value, packages: &[Value], checks: &Index, unavailable: bool) -> Value {
    let release = compatibility(c, checks);
    let retained = retain_archive(c, &release);
    let proof = checks.release(c);
    let package = cached(
        packages,
        c,
        retained || proof.is_some_and(|r| !r["issue"].is_null()),
    )
    .unwrap_or(&Value::Null);
    let zip = archive_member(package, c).is_some();
    let extract = zip
        && providers()[text(&c["provider"])]["keepArchive"] != true
        && (release["gameSelectable"] == true || release["ready"] == true);
    let check = release["patchCheck"] == true || retained || extract;
    let status = if extract {
        json!({"kind":"pending","ready":false,"assessment":"verify","patchCheck":true,"label":"待核验兼容性","reason":"原包已缓存，校验并提取文件后即可在游戏页选择。"})
    } else if retained && release["patchCheck"] != true {
        let mut s = release;
        s["patchCheck"] = json!(true);
        s
    } else if !package.is_null() && !check {
        compatibility(package, checks)
    } else {
        release
    };
    let mut result = c.clone();
    for k in [
        "cachedPackageId",
        "pairedPackId",
        "engine",
        "downloadId",
        "catalogModelId",
        "modelRequirements",
        "requiresArchiveDownload",
    ] {
        remove(&mut result, k);
    }
    if !package.is_null() {
        result["cachedPackageId"] = package["id"].clone();
        if !zip && ((status["assessment"] == "verify" && status["patchCheck"] == true) || retained)
        {
            result["requiresArchiveDownload"] = json!(true);
        }
    }
    if unavailable {
        result["stale"] = json!(true);
    }
    let component = text(&c["component"]);
    if matches!(component, "encore" | "mfg-universal") {
        result["engine"] = describe_with_index(
            component,
            if check || package.is_null() {
                c
            } else {
                package
            },
            checks,
        );
    }
    let pinned = pinned_model(c);
    let model_hash = if text(&c["name"]).eq_ignore_ascii_case(MODEL) {
        c["sha256"].as_str()
    } else {
        pinned.and_then(|p| p["modelSha256"].as_str()).or_else(|| {
            rows(&package["files"])
                .iter()
                .find(|f| f["rel"] == MODEL)
                .and_then(|f| f["sha256"].as_str())
        })
    };
    let checking = retained
        || (status["patchCheck"] == true
            && matches!(text(&status["assessment"]), "verify" | "unsupported"));
    if !checking {
        let files = rows(&definitions()[component]["files"]);
        let fingerprints = if !package.is_null() {
            rows(&package["files"]).to_vec()
        } else if let Some(sha) = model_hash {
            vec![json!({"rel":MODEL,"sha256":sha})]
        } else if files.len() == 1
            && text(&files[0]).eq_ignore_ascii_case(text(&c["name"]))
            && c["sha256"].is_string()
        {
            vec![json!({"rel":files[0],"sha256":c["sha256"]})]
        } else {
            vec![]
        };
        if let Some(pack) = rows(&runtime::catalog()["packs"])
            .iter()
            .chain(&checks.packs)
            .find(|pack| {
                pack["component"] == component
                    && ((c["sha256"].is_string() && pack["sha256"] == c["sha256"])
                        || (!fingerprints.is_empty()
                            && fingerprints.iter().all(|f| {
                                rows(&pack["files"]).iter().any(|file| {
                                    clean_name(file).rsplit('/').next() == Some(&clean_name(f))
                                        && file["sha256"] == f["sha256"]
                                })
                            })))
            })
        {
            result["pairedPackId"] = pack["id"].clone();
        }
    }
    if component == "dlss-nr" {
        if let Some(record) = pinned {
            result["downloadId"] = record["id"].clone();
        }
        if let Some(sha) = model_hash
            && let Some(model) = models::catalog().iter().find(|m| m["sha256"] == sha)
        {
            result["catalogModelId"] = model["id"].clone();
        }
        let mut model = c.clone();
        model["files"] = package["files"].clone();
        model["dllSha256"] = json!(model_hash);
        if let Some(req) = model_requirements(&model) {
            result["modelRequirements"] = req;
        }
    }
    result["compatibility"] = status;
    result
}
pub fn access_status(profile: &Path) -> Value {
    json!({"configured":profile.join("component-github.json").exists(),"available":true})
}
pub fn current_access(profile: &Path, revision: &Value) -> bool {
    let Ok(file) = safe(profile, "component-github.json") else {
        return false;
    };
    if !file.exists() {
        return text(revision).is_empty();
    }
    if !file.metadata().is_ok_and(|meta| meta.len() <= 16384) {
        return false;
    }
    read_json(&file, Value::Null).is_ok_and(|v| {
        v["revision"] == *revision
            && revision.as_str().is_some_and(|s| {
                s.len() == 36
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f' | b'-'))
            })
    })
}
pub fn annotate(
    lib: &Library,
    index: &Value,
    packages: &[Value],
    checks: &Index,
    engines: bool,
    access: bool,
) -> Value {
    let mut result = index.clone();
    for field in [
        "trackedReleases",
        "additionHistory",
        "accessRevision",
        "optionalSourceStaleCount",
    ] {
        remove(&mut result, field);
    }
    let now = Utc::now().timestamp_millis();
    if index["versionSource"] == "public"
        && date(&index["indexGeneratedAt"]).is_some_and(|at| now - at > MAX_AGE)
    {
        result["indexUnavailable"] = json!(true);
        if result["indexProblem"].is_null() {
            result["indexProblem"] = json!("expired");
        }
    }
    let expired = expired(index, now);
    let mut errors = rows(&index["errors"]).to_vec();
    for (repo, ids) in repositories().iter().filter(|(r, _)| expired.contains(r)) {
        for id in ids {
            if !errors.iter().any(|e| e["provider"] == *id) {
                errors.push(
                    json!({"provider":id,"message":"上游版本数据已超过 24 小时，保留上次记录。"}),
                );
            }
        }
        debug_assert!(!repo.is_empty());
    }
    let rate_error =
        |e: &Value| matches!(text(&e["message"]), RATE_LIMIT | "GitHub Token 验证失败");
    if access {
        result["access"] = access_status(&lib.profile);
        if !current_access(&lib.profile, &index["accessRevision"])
            && !(index["accessProblem"] == "locked"
                && result["access"]["configured"] == true
                && index["accessRevision"].is_null())
        {
            for field in ["quota", "apiNextCheckAt", "accessProblem"] {
                remove(&mut result, field);
            }
            result["nextCheckAt"] = json!(0);
            errors.retain(|e| !rate_error(e));
        }
    }
    let candidates = rows(&index["candidates"]);
    if !errors.is_empty() {
        if errors
            .iter()
            .all(|e| repo_for(e) == optional_repo() && !rate_error(e))
        {
            result["optionalSourceStaleCount"] = json!(
                candidates
                    .iter()
                    .filter(|c| repo_for(c) == optional_repo()
                        && (c["stale"] == true || expired.contains(repo_for(c))))
                    .count()
            );
        }
        let mut repos = vec![];
        for e in &errors {
            let repo = repo_for(e);
            if !repo.is_empty() && !repos.contains(&repo) {
                repos.push(repo);
            }
        }
        result["unavailableRepos"] = json!(repos);
    }
    let withdrawn_ids = withdrawn(index);
    let withdrawn: Vec<_> = rows(&index["trackedReleases"])
        .iter()
        .filter(|r| {
            withdrawn_ids.contains(&r["packageId"])
                && packages.iter().any(|p| p["id"] == r["packageId"])
        })
        .collect();
    let mut seen = HashSet::new();
    let mut public = vec![];
    for c in candidates {
        let component = text(&c["component"]);
        if engines && (c["stale"] == true || !matches!(component, "encore" | "mfg-universal")) {
            continue;
        }
        let row = public_candidate(
            c,
            packages,
            checks,
            result["indexUnavailable"] == true || expired.contains(repo_for(c)),
        );
        if !engines
            || (row["stale"] != true
                && (seen.insert(component)
                    || (row["engine"]["verified"] == true && row["engine"]["compatible"] == true)))
        {
            public.push(row)
        }
    }
    if engines {
        return json!({"checkedAt":index["checkedAt"],"candidates":public,"errors":errors,"withdrawn":withdrawn});
    }
    result["withdrawn"] = json!(withdrawn);
    result["candidates"] = Value::Array(public);
    result["errors"] = Value::Array(errors);
    result
}
pub fn status(lib: &Library, packages: &[Value], checks: &Index, engines: bool) -> Result<Value> {
    let index = read_index(lib)?;
    Ok(annotate(lib, &index, packages, checks, engines, true))
}
pub fn downloaded(lib: &Library, pkg: &Value, c: &Value) -> Value {
    let checks = Index::read(&lib.profile);
    let plan = patches::offer(c);
    let version = checks
        .release(c)
        .and_then(|r| r["runtime"]["version"].as_str())
        .or_else(|| {
            plan.as_ref()
                .filter(|p| p["runtime"] == true)
                .and_then(|p| p["version"].as_str())
        })
        .or_else(|| c["version"].as_str())
        .unwrap_or_else(|| text(&pkg["version"]));
    let state = archive_member(pkg, c)
        .map(|_| compatibility(c, &checks))
        .filter(|s| s["assessment"] == "unsupported")
        .unwrap_or_else(|| compatibility(pkg, &checks));
    json!({"ok":true,"package":pkg,"componentVersion":version,"componentName":definitions()[text(&pkg["component"])]["name"],"compatibility":state})
}
