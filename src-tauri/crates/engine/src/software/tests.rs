use super::*;
use crate::{
    components::{
        hash,
        updates::http::{Http, Kind, Reply, Request},
    },
    download::Transfer,
};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{collections::VecDeque, fs, sync::Mutex};
use tempfile::tempdir;

const REPO: &str = "owner/project";
const BASE: &str = "https://github.com/owner/project/releases/download/v0.3.0";
const SETUP: &str = "NeuralFrame-0.3.0-Native-Setup-x64.exe";
const PORTABLE: &str = "NeuralFrame-0.3.0-Native-Portable-x64.exe";
const DATA: &[u8] = b"fixture only - never executed";

struct Mock(Mutex<VecDeque<Reply>>);
impl Mock {
    fn new(replies: Vec<Reply>) -> Self {
        Self(Mutex::new(replies.into()))
    }
}
impl Http for Mock {
    fn send(&self, r: Request, token: Option<&str>, tx: &Transfer) -> Result<Reply> {
        tx.check()?;
        assert!(token.is_none());
        let reply = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected request");
        assert_eq!(r.url, reply.url);
        if r.kind == Kind::Latest {
            assert_eq!(r.limit, 0)
        }
        if reply.body.len() > r.limit {
            bail!("oversize")
        }
        Ok(reply)
    }
}
fn response(url: &str, code: u16, body: &[u8], headers: &[(&str, &str)]) -> Reply {
    Reply {
        code,
        url: url.into(),
        body: body.to_owned(),
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    }
}
fn asset(name: &str) -> Value {
    json!({"browser_download_url":format!("{BASE}/{name}"),"name":name,"size":DATA.len(),"digest":format!("sha256:{}",hash(DATA))})
}
fn api(release: &Value) -> Reply {
    response(
        "https://api.github.com/repos/owner/project/releases/latest",
        200,
        &serde_json::to_vec(release).unwrap(),
        &[],
    )
}
fn check(mut release: Value, edition: Edition) -> Catalog {
    if release.get("tag_name").is_none() {
        release["tag_name"] = json!("v0.3.0")
    }
    lookup(
        "0.2.9",
        REPO,
        edition,
        &Mock::new(vec![api(&release)]),
        &Transfer::default(),
        &mut 0,
    )
}
fn fixture() -> Release {
    check(json!({"assets":[asset(SETUP)]}), Edition::Setup)
        .release
        .unwrap()
}

#[test]
fn platform_match_never_selects_legacy_or_cross_edition_artifacts() {
    let original = asset("NeuralFrame-0.3.0-Setup-x64.exe");
    let catalog = check(json!({"assets":[original,asset(PORTABLE)]}), Edition::Setup);
    assert_eq!(catalog.answer["canInstall"], false);
    assert!(catalog.release.is_none());
    for (edition, expected) in [(Edition::Setup, SETUP), (Edition::Portable, PORTABLE)] {
        let catalog = check(
            json!({"assets":[original,asset(SETUP),asset(PORTABLE)],"body":" Notes \n","name":" Test "}),
            edition,
        );
        assert_eq!(catalog.answer["newer"], true);
        assert_eq!(catalog.answer["notes"], "Notes");
        assert_eq!(catalog.answer["title"], "Test");
        assert_eq!(catalog.release.unwrap().name, expected)
    }
}
#[test]
fn malformed_changed_or_ambiguous_releases_cannot_offer_an_install() {
    for release in [
        json!({"draft":true}),
        json!({"prerelease":true}),
        json!({"tag_name":"v0.3.0-beta"}),
        json!({"tag_name":"0.2.9"}),
        json!({"tag_name":"0.2.8"}),
    ] {
        assert_eq!(check(release, Edition::Setup).answer["newer"], false)
    }
    for (key, value) in [
        ("size", json!(0)),
        ("size", json!(536870913)),
        ("digest", json!("md5:abc")),
        (
            "browser_download_url",
            json!(format!("{BASE}/{SETUP}?other")),
        ),
    ] {
        let mut file = asset(SETUP);
        file[key] = value;
        assert!(
            check(json!({"assets":[file]}), Edition::Setup)
                .release
                .is_none()
        )
    }
    assert!(
        check(
            json!({"assets":[asset(SETUP),asset(SETUP)]}),
            Edition::Setup
        )
        .release
        .is_none()
    );
    let empty = Mock::new(vec![]);
    for repo in ["", "a/b/c", "../owner", "https://github.com/p"] {
        assert!(
            lookup(
                "0.1.0",
                repo,
                Edition::Setup,
                &empty,
                &Transfer::default(),
                &mut 0
            )
            .release
            .is_none()
        )
    }
}
#[test]
fn quota_exhaustion_only_follows_the_exact_repository_tag_and_bounded_sums() {
    let denied = || {
        response(
            "https://api.github.com/repos/owner/project/releases/latest",
            403,
            &[],
            &[("x-ratelimit-remaining", "0")],
        )
    };
    let redirected = |url: &str| {
        response(
            "https://github.com/owner/project/releases/latest",
            302,
            &[],
            &[("location", url)],
        )
    };
    let location = "https://github.com/owner/project/releases/tag/v0.3.0";
    let tx = Transfer::default();
    for bad in [
        "https://github.com/other/project/releases/tag/v0.3.0",
        "https://github.com/owner/project/releases/tag/v0.3.0/path",
    ] {
        let mock = Mock::new(vec![denied(), redirected(bad)]);
        assert!(
            lookup("0.1.0", REPO, Edition::Setup, &mock, &tx, &mut 0)
                .release
                .is_none()
        );
    }
    let mut retry = 0;
    for copies in [1, 2] {
        let sums = format!("{} *{PORTABLE}\r\n", hash(DATA)).repeat(copies);
        let head = |name: &str, n: usize| {
            response(
                &format!("{BASE}/{name}"),
                200,
                &[],
                &[("content-length", &n.to_string())],
            )
        };
        let mut replies = vec![];
        if copies == 1 {
            replies.push(denied())
        }
        replies.extend([
            redirected(location),
            head(PORTABLE, DATA.len()),
            head("SHA256SUMS.txt", sums.len()),
            response(&format!("{BASE}/SHA256SUMS.txt"), 200, sums.as_bytes(), &[]),
        ]);
        let result = lookup(
            "0.1.0",
            REPO,
            Edition::Portable,
            &Mock::new(replies),
            &tx,
            &mut retry,
        );
        assert_eq!(result.release.is_some(), copies == 1);
        assert!(retry > 0)
    }
}
#[test]
fn prefetch_never_creates_an_executable_and_handoff_checks_bytes_again() {
    let dir = tempdir().unwrap();
    let folders = Folders::new(&dir.path().join("cache"), &dir.path().join("下载"));
    let asset = fixture();
    assert_eq!(folders.staged(&asset).unwrap(), None);
    folders
        .stage(&asset, true, &Transfer::default(), |p| {
            Ok(fs::write(p, DATA)?)
        })
        .unwrap();
    assert!(!dir.path().join("下载").exists());
    assert_eq!(folders.staged(&asset).unwrap(), Some(true));
    let dest = dir.path().join("下载/NeuralFrame").join(SETUP);
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, b"unrelated").unwrap();
    assert!(folders.open(&asset, true, |_| panic!()).is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"unrelated");
    fs::remove_file(&dest).unwrap();
    folders
        .open(&asset, true, |p| {
            assert_eq!(p, dest);
            assert!(fs::write(p, b"race").is_err());
            assert_eq!(fs::read(p)?, DATA);
            Ok(())
        })
        .unwrap();
    assert_eq!(folders.staged(&asset).unwrap(), Some(false));
    fs::write(&dest, vec![1; DATA.len()]).unwrap();
    assert!(folders.open(&asset, false, |_| panic!()).is_err());
}
#[test]
fn cancelled_corrupt_or_linked_data_cannot_be_offered_to_the_shell() {
    let dir = tempdir().unwrap();
    let folders = Folders::new(dir.path(), dir.path());
    let asset = fixture();
    let tx = Transfer::default();
    assert!(
        folders
            .stage(&asset, false, &tx, |p| Ok(fs::write(p, b"incomplete")?))
            .is_err()
    );
    assert!(
        folders
            .stage(&asset, false, &tx, |p| {
                fs::write(p, DATA)?;
                tx.cancel(false);
                Ok(())
            })
            .is_err()
    );
    assert_eq!(folders.staged(&asset).unwrap(), None);
    assert_eq!(
        fs::read_dir(dir.path().join("NeuralFrame"))
            .unwrap()
            .count(),
        0
    );
    let link = dir.path().join("original");
    fs::write(&link, DATA).unwrap();
    fs::hard_link(link, dir.path().join("NeuralFrame").join(SETUP)).unwrap();
    assert!(folders.open(&asset, false, |_| panic!()).is_err());
}

/// Validate both artifact names through the same offline page fallback and
/// staging checks used in the desktop. Package QA supplies the built files,
/// while a clean checkout uses inert, distinct contents for the two editions.
#[test]
fn bridge_release_and_future_editions_use_disjoint_exact_names() {
    for (version, current) in [("1.1.0", "1.0.0"), ("1.1.1", "1.1.0"), ("2.0.0", "1.1.0")] {
        for (edition, kind) in [(Edition::Setup, "Setup"), (Edition::Portable, "Portable")] {
            let old = format!("NeuralFrame-{version}-Native-{kind}-x64.exe");
            let new = format!("NeuralFrame-{version}-x64-{kind}.exe");
            let (expected, wrong) = if version == "1.1.0" {
                (old, new)
            } else {
                (new, old)
            };
            let make = |name: &str| {
                json!({"name":name,"size":DATA.len(),"digest":format!("sha256:{}",hash(DATA)),
                "browser_download_url":format!("https://github.com/{REPO}/releases/download/v{version}/{name}")})
            };
            let mut assets = vec![
                make(&wrong),
                make(&format!("NeuralFrame-{version}-{kind}-x64.exe")),
                make(&format!("NeuralFrame-{version}-x64-Standalone.zip")),
            ];
            let resolve = |files: &[Value]| {
                lookup(
                    current,
                    REPO,
                    edition,
                    &Mock::new(vec![api(
                        &json!({"tag_name":format!("v{version}"),"assets":files}),
                    )]),
                    &Transfer::default(),
                    &mut 0,
                )
            };
            assert!(resolve(&assets).release.is_none());
            assets.push(make(&expected));
            assert_eq!(resolve(&assets).release.unwrap().name, expected);
        }
    }
}
#[test]
fn native_release_manifest_resolves_both_windows_editions() -> Result<()> {
    let profile = tempdir()?;
    let fixture = tempdir()?;
    let (directory, version) = match std::env::var_os("NEURALFRAME_TEST_INSTALLERS_DIR") {
        Some(dir) => (std::path::PathBuf::from(dir), env!("CARGO_PKG_VERSION")),
        None => {
            let dir = fixture.path();
            let second = b"inert portable";
            fs::write(dir.join(SETUP), DATA)?;
            fs::write(dir.join(PORTABLE), second)?;
            fs::write(
                dir.join("SHA256SUMS.txt"),
                format!("{}  {SETUP}\n{}  {PORTABLE}\n", hash(DATA), hash(second)),
            )?;
            (dir.to_owned(), "0.3.0")
        }
    };
    let sums = fs::read(directory.join("SHA256SUMS.txt"))?;
    let downloads = profile.path().join("Downloads");
    let folders = Folders::new(profile.path(), &downloads);
    let root = format!("https://github.com/{REPO}/releases");
    let base = format!("{root}/download/v{version}");
    let head = |name: &str, size: u64| {
        response(
            &format!("{base}/{name}"),
            200,
            &[],
            &[("content-length", &size.to_string())],
        )
    };
    for edition in [Edition::Setup, Edition::Portable] {
        let name = edition.filename(version);
        let size = fs::metadata(directory.join(&name))?.len();
        let mock = Mock::new(vec![
            response(
                &format!("https://api.github.com/repos/{REPO}/releases/latest"),
                403,
                &[],
                &[("x-ratelimit-remaining", "0")],
            ),
            response(
                &format!("{root}/latest"),
                302,
                &[],
                &[("location", &format!("{root}/tag/v{version}"))],
            ),
            head(&name, size),
            head("SHA256SUMS.txt", sums.len() as u64),
            response(&format!("{base}/SHA256SUMS.txt"), 200, &sums, &[]),
        ]);
        let result = lookup("0.0.0", REPO, edition, &mock, &Transfer::default(), &mut 0);
        let asset = result
            .release
            .expect("native update metadata must be resolvable");
        assert_eq!(asset.name, name);
        // Dist is a read-only source. Exercise the updater's own download
        // layout in a scratch profile and intercept the shell handoff.
        let private = edition == Edition::Setup;
        assert_eq!(folders.staged(&asset)?, None);
        folders.stage(&asset, private, &Transfer::default(), |pending| {
            fs::copy(directory.join(&name), pending)?;
            Ok(())
        })?;
        assert_eq!(folders.staged(&asset)?, Some(private), "{name}");
        folders.open(&asset, private, |verified| {
            assert_eq!(verified, downloads.join("NeuralFrame").join(&name));
            assert_eq!(crate::storage::sha256(verified)?, asset.sha256());
            Ok(())
        })?;
        assert_eq!(folders.staged(&asset)?, Some(false));
        assert!(mock.0.lock().unwrap().is_empty());
    }
    Ok(())
}
