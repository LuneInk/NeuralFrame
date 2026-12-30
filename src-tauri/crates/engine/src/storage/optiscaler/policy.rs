//! Keep catalog availability separate from deployment verification. A stamp
//! is sufficient to populate the picker, never to authorize a DLL write.
use super::*;
use crate::components::{Library, compare_versions, patches::Index, version_parts};
use std::collections::HashMap;

pub fn checked_release(profile: &Path, version: &str) -> Result<Value> {
    if let Some(record) = releases().iter().find(|r| r["version"] == version) {
        return Ok(record.clone());
    }
    if version.contains("+nf.") {
        return Index::read(profile)
            .releases
            .into_iter()
            .find(|r| r["version"] == version)
            .ok_or_else(|| anyhow::anyhow!("找不到此构建的核验记录，请在组件页重新校验。"));
    }
    Ok(releases()[0].clone())
}
fn fallback<'a>(v: &'a Value, default: &'a Value) -> &'a Value {
    if text(v).is_empty() { default } else { v }
}
pub fn available_builds(profile: &Path, library: &Library) -> Value {
    let catalog = library.catalog().unwrap_or_default();
    let status = library.optiscaler_status();
    let mut archives = HashMap::new();
    for package in rows(&catalog["packages"])
        .iter()
        .filter(|p| p["component"] == "optiscaler")
    {
        let cached = library.present(package);
        let withdrawn = rows(&status["withdrawn"]).contains(&package["id"]);
        for file in rows(&package["files"])
            .iter()
            .filter(|f| text(&f["rel"]).to_ascii_lowercase().ends_with(".zip"))
        {
            let entry = archives
                .entry(text(&file["sha256"]))
                .or_insert((false, true));
            entry.0 |= cached;
            entry.1 &= withdrawn;
        }
    }
    let index = Index::read(profile);
    Value::Array(releases().iter().chain(&index.releases).filter_map(|release|{
        let mut candidates=rows(&status["candidates"]).iter().filter(|c| c["sha256"]==release["sha256"]);
        let (cached,withdrawn)=archives.get(text(&release["sha256"])).copied().unwrap_or_default();
        if withdrawn && !candidates.clone().any(|c| c["stale"]!=true && c["prerelease"]!=true){return None}
        let any=candidates.clone().next().is_some();
        let stale=any && candidates.clone().all(|c| c["stale"]==true);
        let prerelease=any && candidates.all(|c| c["prerelease"]==true);
        let version=&release["version"];
        let meta=build(text(version)).unwrap_or(&Value::Null);
        Some(json!({
            "version":version,"label":fallback(&release["label"],version),
            "cached":cached || catalog::cached_archive(profile,release),"stale":stale,"prerelease":prerelease,
            "optionalUpdate":release["optionalUpdate"]==true,"channel":meta["channel"].as_str().unwrap_or("original"),
            "upstreamVersion":fallback(&meta["upstreamVersion"],version),"size":release["size"].as_u64().unwrap_or_default()
        }))
    }).collect())
}

fn stable(option: &Value) -> bool {
    let parts = version_parts(text(&option["version"]), false);
    !text(&parts["version"]).is_empty()
        && parts["stage"].as_i64().is_some_and(|s| s >= 0)
        && !["prerelease", "stale", "withdrawn"]
            .iter()
            .any(|key| option[key] == true)
}

pub fn resolve_version(policy: &Value, builds: &Value, installed: Option<&str>) -> Value {
    let default = &releases()[0]["version"];
    let recommended_policy = json!({"mode":"recommended"});
    let policy = if text(&policy["mode"]).is_empty() {
        &recommended_policy
    } else {
        policy
    };
    let mut options=rows(builds).iter().filter(|r| !text(&r["version"]).is_empty()).map(|r|{
        let version=&r["version"];
        json!({
            "kind":"optiscaler","component":"optiscaler","optionValue":version,"buildVersion":version,
            "version":fallback(&r["upstreamVersion"],version),"displayVersion":version,
            "label":fallback(&r["label"],version),"channel":r["channel"].as_str().unwrap_or("original"),
            "prerelease":r["prerelease"]==true,"withdrawn":r["withdrawn"]==true,"stale":r["stale"]==true,
            "cached":r["cached"]==true,"optionalUpdate":r["optionalUpdate"]==true,
            "recommended":version==default,"size":r["size"].as_u64().unwrap_or_default(),
            "dependency":format!("optiscaler:{}",text(version)),"downloadName":format!("OptiScaler {}",text(version))
        })
    }).collect::<Vec<_>>();
    options.sort_by(|a, b| {
        compare_versions(text(&b["version"]), text(&a["version"]))
            .then_with(|| (b["channel"] == "original").cmp(&(a["channel"] == "original")))
            .then_with(|| (b["cached"] == true).cmp(&(a["cached"] == true)))
            .then_with(|| (b["recommended"] == true).cmp(&(a["recommended"] == true)))
            .then_with(|| text(&a["buildVersion"]).cmp(text(&b["buildVersion"])))
    });
    let recommended = options.iter().find(|o| o["recommended"] == true);
    let latest = options.iter().find(|o| stable(o));
    let planned = match text(&policy["mode"]) {
        "recommended" => recommended,
        "latest" => latest,
        "pinned" => options
            .iter()
            .find(|o| o["buildVersion"] == policy["buildVersion"]),
        _ => None,
    }
    .filter(|o| o["withdrawn"] != true);
    let installed = installed.filter(|s| !s.is_empty());
    let same =
        installed.is_some() && planned.is_some_and(|p| p["buildVersion"].as_str() == installed);
    let newer = |opt: &&Value| {
        installed.is_some_and(|v| compare_versions(text(&opt["version"]), v).is_gt())
    };
    let needs = planned
        .filter(|p| p["cached"] != true)
        .map(|p| json!({"dependency":p["dependency"],"name":p["downloadName"],"size":p["size"]}));
    json!({
        "component":"optiscaler","mode":policy["mode"],"policy":policy,"options":options,
        "installed":{"present":installed.is_some(),"version":installed,"label":installed},
        "recommended":recommended,"latestCompatible":latest,"planned":planned,"unavailable":planned.is_none(),
        "needsDownload":needs,"alreadyInstalled":same,"hasChange":!same && installed.is_some() && planned.is_some(),
        "hasUpdate":!same && planned.filter(newer).is_some(),"availableUpdate":latest.filter(newer)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_pins_survive_but_latest_uses_stable_verified_releases() {
        let builds = json!([
            {"version":"0.2.0-patch1","cached":true},{"version":"0.3.0","withdrawn":true},
            {"version":"0.6.0","prerelease":true},{"version":"0.7.0-beta1"},
            {"version":"0.8.0","stale":true,"size":32},{"version":"0.2.0+local","upstreamVersion":"0.2.0-patch1","channel":"localized"}
        ]);
        let latest = resolve_version(&json!({"mode":"latest"}), &builds, Some("0.1.0"));
        assert_eq!(latest["planned"]["buildVersion"], "0.2.0-patch1");
        assert_eq!(latest["hasUpdate"], true);
        assert!(latest["needsDownload"].is_null());
        for (name, unavailable) in [("0.8.0", false), ("0.3.0", true), ("removed", true)] {
            let next =
                resolve_version(&json!({"mode":"pinned","buildVersion":name}), &builds, None);
            assert_eq!(next["unavailable"], unavailable);
            if !unavailable {
                assert_eq!(next["needsDownload"]["size"], 32)
            }
        }
    }
}
