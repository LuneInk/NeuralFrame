use super::*;

const STAMP: &str = "2026-04-03T11:12:13.000Z";

fn release(repo: &str, tag: &str) -> Value {
    let name = "renodx-mfgunlock.addon64";
    json!({"id":3,"tag_name":tag,"prerelease":false,"published_at":STAMP,
        "assets":[{"name":name,"id":2,"size":9,"digest":null,"created_at":STAMP,
            "browser_download_url":asset_url(repo,tag,name)}]})
}
#[test]
fn compaction_checks_origin_and_rebuilds_official_asset_urls() -> Result<()> {
    let repo = text(&providers()["mfg"]["repo"]);
    let mut raw = release(repo, "stable/a +测");
    let asset_url = raw["assets"][0]["browser_download_url"].clone();
    assert_eq!(
        asset_url,
        format!(
            "https://github.com/{repo}/releases/download/stable%2Fa%20%2B%E6%B5%8B/renodx-mfgunlock.addon64"
        )
    );
    let mut parsed = compact_release(repo, &raw, 3)?;
    assert!(parsed["assets"][0].get("browser_download_url").is_none());
    raw["assets"][0]["browser_download_url"] = json!("https://untrusted.invalid/test");
    assert!(compact_release(repo, &raw, 3).is_err());
    parsed["assets"][0]["browser_download_url"] = raw["assets"][0]["browser_download_url"].clone();
    let data = json!({"schema":3,"generatedAt":STAMP,"repos":{repo:{"status":"ok","checkedAt":STAMP,"rows":[parsed]}}});
    let time = timestamp(&data["generatedAt"], V3)?;
    let index = parse_v3(&data, time)?;
    assert_eq!(
        index["repos"][repo][0]["assets"][0]["browser_download_url"],
        asset_url
    );
    assert!(validate_v3(&data, time).is_err());
    assert!(expired(&parse_v3(&data, time + MAX_AGE + 1).unwrap_err()));
    assert!(parse_v3(&data, time + MAX_AGE).is_ok());
    assert!(url("a/..", 3).is_none());
    assert!(url("a/b?x", 2).is_none());
    assert_eq!(
        url("example/NeuralFrame", 3).as_deref(),
        Some(
            "https://raw.githubusercontent.com/example/NeuralFrame/component-index-v3/versions-v3.json"
        )
    );
    assert_eq!(
        endpoint("crosire/reshade", 3).as_deref(),
        Some("https://api.github.com/repos/crosire/reshade/tags?per_page=100")
    );
    Ok(())
}
#[test]
fn partial_publications_need_one_current_repository_and_keep_independent_errors() -> Result<()> {
    let repo = text(&providers()["mfg"]["repo"]);
    let now = timestamp(&json!(STAMP), V3)?;
    let old = "2026-03-01T00:00:00Z";
    let release = compact_release(repo, &release(repo, "v2"), 3)?;
    let mut data = json!({"schema":3,"generatedAt":STAMP,"repos":{
        repo:{"status":"ok","checkedAt":old,"rows":[release]},
        "crosire/reshade":{"status":"ok","checkedAt":STAMP,"rows":[{"name":"v6.0"}]}
    }});
    let index = parse_v3(&data, now)?;
    assert_eq!(
        index["repoStates"][repo],
        json!({"status":"stale","checkedAt":old,"error":"expired"})
    );
    assert_eq!(index["repoStates"]["crosire/reshade"]["status"], "ok");
    data["repos"]["crosire/reshade"]["rows"][0]["name"] = json!("../invalid");
    assert!(expired(&parse_v3(&data, now).unwrap_err()));
    data["repos"][repo]["checkedAt"] = json!(STAMP);
    assert_eq!(
        parse_v3(&data, now)?["repoStates"]["crosire/reshade"]["status"],
        "invalid"
    );
    Ok(())
}
