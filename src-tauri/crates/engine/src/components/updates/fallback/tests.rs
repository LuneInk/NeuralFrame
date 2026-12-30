use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const MFG: &str = "mavismmg/MFGAdaUnlock-RenoDx";
const FILE: &str = "renodx-mfgunlock.addon64";
const WHEN: &str = "2026-01-01T00:00:00Z";

#[derive(Default)]
struct Offline {
    hits: AtomicUsize,
    heads: AtomicUsize,
    missing_digest: bool,
    remove_file: bool,
    wrong_owner: bool,
    abort: bool,
}
impl Http for Offline {
    fn send(&self, req: Request, token: Option<&str>, tx: &Transfer) -> Result<Reply> {
        assert!(token.is_none() && req.etag.is_none());
        self.hits.fetch_add(1, Ordering::Relaxed);
        if self.abort {
            tx.cancel(false);
        }
        let mut reply = Reply {
            code: 200,
            headers: HashMap::new(),
            url: req.url.clone(),
            body: vec![],
        };
        let path = req
            .url
            .strip_prefix("https://github.com/")
            .expect("public host");
        if req.kind == Kind::Head {
            assert_eq!(req.limit, 0);
            assert!(path.ends_with(FILE));
            self.heads.fetch_add(1, Ordering::Relaxed);
            reply.headers.insert("content-length".into(), "1234".into());
        } else if path.ends_with(".git/info/refs?service=git-upload-pack") {
            assert_eq!(req.limit, 2 * MB);
            reply.body =
                b"abc refs/tags/v6.9.1\nabc refs/tags/v6.10.0\nabc refs/tags/v6.10.0^{}\n".to_vec();
        } else if path == format!("{MFG}/releases/latest") {
            assert_eq!(req.limit, 5 * MB);
            let repo = if self.wrong_owner {
                "another/project"
            } else {
                MFG
            };
            reply.url.clear();
            reply.body=format!(r#"<head><meta property="og:url" content="https://github.com/{repo}/releases/tag/v2"></head>"#).into_bytes();
        } else if path == format!("{MFG}/releases/expanded_assets/v2") {
            assert_eq!(req.limit, 2 * MB);
            let mut html = format!(r#"<li><a href="/{MFG}/archive/refs/tags/v2.zip"></a></li>"#);
            if !self.remove_file {
                let digest = if self.missing_digest {
                    String::new()
                } else {
                    format!(r#"value="sha256:{}""#, "A".repeat(64))
                };
                html.push_str(&format!(
                    r#"<li><a href="/{MFG}/releases/download/v2/{FILE}"></a><input {digest}></li>"#
                ));
            }
            reply.body = html.into_bytes();
        } else if path.ends_with("/releases/tag/payloads") {
            assert_eq!(req.limit, 5 * MB);
        } else if path.ends_with("/releases/expanded_assets/payloads") {
            let repo = optional_repo();
            reply.body=format!(r#"<li><a href="/{repo}/releases/download/payloads/rtxfg-1.2.3-dx12-vulkan-r2-hf3-complete-ff.zip"></a></li>"#).into_bytes();
        } else {
            reply.code = 503;
        }
        Ok(reply)
    }
}
#[test]
fn latest_reuses_verified_size_and_identity_without_credentials() -> Result<()> {
    let http = Offline::default();
    let tx = Transfer::default();
    let mut fresh = published_release(MFG, &["mfg"], &[], &http, &tx)?;
    assert_eq!(fresh.coverage, "latest");
    assert_eq!(fresh.items.len(), 1);
    assert_eq!(fresh.items[0]["size"], 1234);
    assert_eq!(fresh.items[0]["downloadable"], true);
    assert_eq!(fresh.items[0]["sha256"], "a".repeat(64));
    fresh.items[0]["id"] = json!("original");
    fresh.items[0]["publishedAt"] = json!(WHEN);
    let repeat = published_release(MFG, &["mfg"], &fresh.items, &http, &tx)?;
    assert_eq!(repeat.items, fresh.items);
    assert_eq!(http.heads.load(Ordering::Relaxed), 1);
    let http = Offline {
        wrong_owner: true,
        ..Default::default()
    };
    assert!(published_release(MFG, &["mfg"], &[], &http, &tx).is_err());
    assert_eq!(http.hits.load(Ordering::Relaxed), 1);
    Ok(())
}
#[test]
fn fixed_payloads_and_git_tag_advertisements_cover_the_whole_source() -> Result<()> {
    let http = Offline::default();
    let tx = Transfer::default();
    let tags = published_release("crosire/reshade", &["reshade"], &[], &http, &tx)?;
    assert_eq!(tags.items.len(), 2);
    assert_eq!(tags.items[0]["version"], "6.10.0");
    assert_eq!(tags.coverage, "full");
    let page = published_release(
        optional_repo(),
        &["optiscaler-presr", "sm86-delta"],
        &[],
        &http,
        &tx,
    )?;
    assert_eq!(page.coverage, "full");
    assert_eq!(page.items[0]["version"], "1.2.3+rtxfg.2.hf3");
    assert_eq!(page.items[0]["downloadable"], false);
    Ok(())
}
#[test]
fn supplemental_results_preserve_failed_sources_and_protect_local_builds() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let lib = Library::new(tmp.path(), &tmp.path().join("runtime"));
    let old = json!({"sourcesVersion":SOURCES_VERSION,
        "errors":[{"provider":"mfg","message":RATE_LIMIT},{"provider":"universal","message":RATE_LIMIT},
            {"provider":"feeder","message":"offline"}],
        "etags":{MFG:"previous","dashdogy/MFG-Unlocker":"keep"},
        "trackedReleases":[{"provider":"mfg","component":"mfg","tag":"v2","packageId":"saved","assetName":FILE,"withdrawn":false}],
        "repositoryChecks":{MFG:{"at":WHEN,"coverage":"full","source":"direct"}},
        "candidates":[{"provider":"mfg","tag":"v2"},{"provider":"mfg","tag":"v1"},{"provider":"universal","tag":"v3"}]});
    for remove_file in [false, true] {
        let mut index = old.clone();
        let http = Offline {
            missing_digest: true,
            remove_file,
            ..Default::default()
        };
        let mut observations = vec![];
        supplement(
            &lib,
            &mut index,
            &mut observations,
            &http,
            &Transfer::default(),
        )?;
        assert_eq!(index["repositoryChecks"][MFG]["completeAt"], WHEN);
        assert_eq!(index["publishedCheck"]["total"], 2);
        assert_eq!(index["publishedCheck"]["checked"], 1);
        assert_eq!(index["trackedReleases"][0]["withdrawn"], remove_file);
        assert_eq!(index["etags"], json!({"dashdogy/MFG-Unlocker":"keep"}));
        assert_eq!(observations.len(), 1);
        assert_eq!(observations[0]["coverage"], "latest");
        assert_eq!(
            rows(&index["candidates"]).len(),
            if remove_file { 2 } else { 3 }
        );
        assert_eq!(http.heads.load(Ordering::Relaxed), 0);
    }
    let http = Offline {
        abort: true,
        ..Default::default()
    };
    let mut index = old.clone();
    let mut observations = vec![];
    assert!(
        supplement(
            &lib,
            &mut index,
            &mut observations,
            &http,
            &Transfer::default()
        )
        .is_err()
    );
    assert_eq!(index, old);
    assert!(observations.is_empty());
    Ok(())
}
