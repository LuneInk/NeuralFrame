//! Cross-runtime media and deployment fixtures. Each test gets a fresh
//! profile and a game made only of inert PE headers and small text files.
use super::{items, locations, overlay};
use crate::{
    components::{self, Library},
    history::{self, History},
    library::{self, cards, inspection},
    profile,
    review::{Hooks, Review, Sessions},
    storage::{
        restore,
        transaction::{MANIFEST, PENDING, Transaction},
    },
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

const ORIGINAL: &str = "original-原件";
const DEPLOYED: &str = "deployed-新版本";

struct Offline;
impl Hooks for Offline {
    fn consent(&self, _: &Path, _: &Value) -> Result<bool> {
        Ok(true)
    }
    fn checks(&self, _: &Path, _: &Value) -> Result<Vec<Value>> {
        Ok(vec![])
    }
    fn grace_period(&self) {}
}

struct Fixture {
    tmp: TempDir,
    profile: PathBuf,
    game: PathBuf,
    exe: PathBuf,
    replaced: PathBuf,
    added: PathBuf,
    seeded: Value,
}

impl Fixture {
    fn new() -> Result<Self> {
        let tmp = tempfile::Builder::new()
            .prefix("nf-disk-format-")
            .tempdir()?;
        fs::write(
            tmp.path().join("test-only.txt"),
            "NeuralFrame parity fixture",
        )?;
        let profile = tmp.path().join("Profile");
        let game = tmp.path().join("测试 Game");
        let mut fixture = Self {
            tmp,
            profile,
            exe: game.join("Bin/Example.exe"),
            replaced: game.join("Bin/known.dll"),
            added: game.join("Bin/extra/managed.ini"),
            game,
            seeded: Value::Null,
        };
        fixture.seeded = fixture.js("seed")?;
        Ok(fixture)
    }

    fn js(&self, mode: &str) -> Result<Value> {
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test/native/fixtures/legacy.cjs");
        let output = Command::new("node")
            .arg(script)
            .arg(mode)
            .arg(self.tmp.path())
            .env_remove("NODE_OPTIONS")
            .env_remove("NEURALFRAME_USE_RUST")
            .env("NEURALFRAME_USER_DATA", &self.profile)
            .env("APPDATA", &self.profile)
            .env("LOCALAPPDATA", &self.profile)
            .current_dir(self.tmp.path())
            .output()
            .context("Run reference fixture using Node.js")?;
        if mode == "interrupted" && output.status.code() == Some(73) {
            return Ok(Value::Null);
        }
        ensure!(
            output.status.success(),
            "JS {mode}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout)
            .with_context(|| format!("JS {mode}: {}", String::from_utf8_lossy(&output.stdout)))
    }

    fn settings(&self) -> Result<Value> {
        profile::load(&self.profile.join("library.json")).map_err(anyhow::Error::msg)
    }
    fn library(&self) -> Library {
        Library::new(&self.profile, self.tmp.path())
    }
    fn overlays(&self) -> overlay::Library {
        overlay::Library::new(&self.profile, &self.tmp.path().join("panel.addon64"), &[])
    }
    fn reviewed(
        &self,
        request: &Value,
        work: impl Fn(&Value, &mut Transaction) -> Result<Value>,
    ) -> Result<Value> {
        let store = Review::new(&self.profile);
        let plan = store.plan_reviewed(&self.game, request, &Offline, &work)?;
        ensure!(
            items(&plan["conflicts"]).is_empty(),
            "Unexpected conflict: {plan}"
        );
        let answer = store.confirm_reviewed(
            &Sessions::default(),
            &self.game,
            request,
            &plan["signature"],
            &Offline,
            &work,
        )?;
        ensure!(answer["ok"] == true, "Unexpected result: {answer}");
        Ok(answer)
    }
    fn deploy_in(&self, tx: &mut Transaction) -> Result<Value> {
        let mut m = tx.begin_manifest(&self.exe, "dxgi", false)?;
        m["route"] = json!("native");
        m["hardwareProfile"] = json!("rtx40_desktop");
        tx.write_tracked(
            &mut m,
            &self.replaced,
            DEPLOYED.as_bytes(),
            &json!({"kind":"runtime","oldVersion":"1.0.0.0","newVersion":"2.0.0.0"}),
        )?;
        tx.write_tracked(&mut m, &self.added, b"managed", &json!({"kind":"config"}))?;
        Ok(json!({"ok":true,"inventoryManifest":m}))
    }
    fn deploy(&self) -> Result<()> {
        self.reviewed(
            &json!({"kind":"install","requestedRoute":"native"}),
            |_, tx| self.deploy_in(tx),
        )?;
        let manifest = components::read_json(&self.game.join(MANIFEST), Value::Null)?;
        History::new(&self.profile).record(&self.game, &manifest, "install", Some("测试 Game"))?;
        Ok(())
    }
    fn restore_in(&self, tx: &mut Transaction) -> Result<Value> {
        restore::run(tx, &self.profile, &mut |_| {})
    }
    fn restore(&self) -> Result<()> {
        let answer = self.reviewed(&json!({"kind":"restore"}), |_, tx| self.restore_in(tx))?;
        let manifest = &answer["inventoryManifest"];
        History::new(&self.profile).record(
            &self.game,
            manifest,
            if manifest.is_object() {
                "restore"
            } else {
                "recovery"
            },
            Some("测试 Game"),
        )?;
        self.library().clear_selection(&self.game)?;
        Ok(())
    }

    fn verify_originals(&self) -> Result<()> {
        assert_eq!(fs::read_to_string(&self.replaced)?, ORIGINAL);
        assert!(!self.added.exists());
        assert!(self.exe.exists());
        assert!(!self.game.join(MANIFEST).exists());
        assert!(!self.game.join(PENDING).exists());
        assert!(!restore::has_pending_recovery(&self.game));
        assert!(!locations::has_backup(&self.game)?);
        Ok(())
    }

    /// Both applications must agree on stored evidence and on which games
    /// to preserve even after a settings reset has removed all manual entries.
    fn compare(&self, js: &Value) -> Result<()> {
        let settings = self.settings()?;
        let folders = history::known_folders(&settings, &[]);
        assert_eq!(json!(folders), js["folders"]);
        let mut warning = false;
        let imports = history::from_manifests(&folders, &mut warning);
        assert!(!warning);
        assert_eq!(json!(imports), js["imports"]);
        let saved = History::new(&self.profile).deployment_rows()?;
        assert_eq!(json!(saved), js["history"]);
        let overlays = self.overlays().installed_records()?;
        assert_eq!(json!(overlays), js["overlays"]);
        let known = locations::collect(&self.profile, &folders, &saved)?;
        assert_eq!(
            json!(locations::tracked(&self.profile, &saved)?),
            js["tracked"]
        );
        assert_eq!(
            json!(locations::candidates(&known, &overlays)),
            js["candidates"]
        );
        assert_eq!(locations::has_backup(&self.game)?, js["backup"]);
        assert_eq!(self.library().game_profile(&self.game)?, js["profile"]);
        assert_eq!(Review::new(&self.profile).read(&self.game)?, js["review"]);
        assert_eq!(
            components::read_json(&self.game.join(MANIFEST), Value::Null)?,
            js["manifest"]
        );
        Ok(())
    }
}

#[test]
fn legacy_profile_versions_posters_cache_and_overlay_receipts_round_trip() -> Result<()> {
    let f = Fixture::new()?;
    let mut settings = f.settings()?;
    let key = library::key_for(&f.game);
    assert_eq!(key, f.seeded["key"]);
    assert_eq!(library::api_preference(&settings, &f.game, &f.exe), "d3d11");
    assert_eq!(library::reshade_proxy(&settings, &f.game, &f.exe), "d3d11");
    assert_eq!(settings["addonFiles"][0]["path"], settings["addon"]);
    assert_eq!(f.library().game_profile(&f.game)?, f.seeded["profile"]);
    let items = cards::add_manual(library::Library::default(), &settings);
    let cards = cards::present(&settings, &items);
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0]["poster"]["custom"], true);
    assert_eq!(cards[0]["favorite"], true);
    assert_eq!(cards[0]["cached"]["api"], "DirectX 12");
    assert_eq!(cards[0]["hero"], settings["art"][&key]["hero"]);
    let scan = inspection::browse_game(&f.game, &f.profile);
    assert_eq!(scan["chosen"]["apiLabel"], f.seeded["api"]);
    let cache = components::read_json(&f.profile.join("inspection-symbols-v1.json"), Value::Null)?;
    assert!(super::items(&cache["entries"]).iter().any(|row| {
        row[1]["stamp"]
            .as_str()
            .is_some_and(|s| s.starts_with("win1:"))
    }));
    assert_eq!(f.js("rescan")?["api"], f.seeded["api"]);
    library::write_preference(
        &mut settings["apiOverrides"],
        &f.game,
        Some(&f.exe),
        json!("d3d12"),
        &json!("auto"),
    );
    components::write_json(&f.profile.join("library.json"), &settings)?;
    f.library()
        .save_policies(&f.game, &json!({"dlss-sr":{"mode":"recommended"}}))?;
    let installed = f.js("overlay-install")?;
    let from_js = f.js("inspect")?;
    assert_eq!(from_js["api"], "d3d12");
    assert_eq!(from_js["proxy"], "d3d11");
    assert_eq!(from_js["version"], "0.7.7");
    assert_eq!(
        from_js["settings"]["futureExtension"],
        json!({"retainMe":["one",2]})
    );
    f.compare(&from_js)?;
    f.overlays().uninstall(super::text(&installed["id"]))?;
    f.overlays().install("builtin", &f.exe)?;
    f.compare(&f.js("inspect")?)?;
    assert_eq!(f.js("overlay-remove")?, json!([]));
    assert!(f.overlays().installed_records()?.is_empty());
    Ok(())
}

#[test]
fn js_install_native_restore_and_archived_residual_recovery() -> Result<()> {
    let f = Fixture::new()?;
    f.js("deploy")?;
    let installed = f.js("inspect")?;
    f.compare(&installed)?;
    assert_eq!(fs::read_to_string(&f.replaced)?, DEPLOYED);
    assert_eq!(installed["tracked"], json!([f.game]));
    f.restore()?;
    f.verify_originals()?;
    let restored = f.js("inspect")?;
    f.compare(&restored)?;
    assert_eq!(restored["tracked"], json!([]));
    assert_eq!(restored["history"][1]["action"], "restore");
    fs::write(&f.replaced, DEPLOYED)?;
    assert!(restore::recoverable_manifest(&f.game)?.is_some());
    f.compare(&f.js("inspect")?)?;
    f.js("restore")?;
    f.verify_originals()?;
    assert_eq!(f.js("clear")?, json!([]));
    assert_eq!(
        History::new(&f.profile).list(&history::known_folders(&f.settings()?, &[]))["rows"],
        json!([])
    );
    Ok(())
}

#[test]
fn native_install_js_restore_and_archived_residual_recovery() -> Result<()> {
    let f = Fixture::new()?;
    f.deploy()?;
    let installed = f.js("inspect")?;
    f.compare(&installed)?;
    assert_eq!(installed["manifest"]["route"], "native");
    assert_eq!(installed["tracked"], json!([f.game]));
    assert_eq!(fs::read_to_string(&f.replaced)?, DEPLOYED);
    let restored = f.js("restore")?;
    f.verify_originals()?;
    f.compare(&restored)?;
    assert_eq!(restored["tracked"], json!([]));
    fs::write(&f.replaced, DEPLOYED)?;
    f.compare(&f.js("inspect")?)?;
    f.restore()?;
    f.verify_originals()?;
    History::new(&f.profile).clear()?;
    assert_eq!(f.js("inspect")?["history"], json!([]));
    Ok(())
}

#[test]
fn interrupted_js_install_is_recoverable_without_history_or_settings() -> Result<()> {
    let f = Fixture::new()?;
    f.js("interrupted")?;
    assert!(f.game.join(PENDING).exists());
    assert_eq!(fs::read_to_string(&f.replaced)?, DEPLOYED);
    fs::remove_file(f.profile.join("library.json"))?;
    let mut preview = Transaction::begin_restore(&f.game, true)?;
    let result = f.restore_in(&mut preview)?;
    assert_eq!(result["ok"], true);
    assert_eq!(preview.read(&f.replaced)?, ORIGINAL.as_bytes());
    assert_eq!(fs::read_to_string(&f.replaced)?, DEPLOYED);
    assert!(f.game.join(PENDING).exists());
    f.restore()?;
    f.verify_originals()?;
    Ok(())
}

#[test]
fn js_recovers_native_interrupted_first_install_and_interrupted_restore() -> Result<()> {
    for during_restore in [false, true] {
        let f = Fixture::new()?;
        if during_restore {
            f.deploy()?;
            let mut interrupted = Transaction::begin_restore(&f.game, false)?;
            f.restore_in(&mut interrupted)?;
            interrupted.interrupt_for_test();
        } else {
            let mut interrupted = Transaction::begin(&f.game, false)?;
            f.deploy_in(&mut interrupted)?;
            interrupted.interrupt_for_test();
        }
        assert!(f.game.join(PENDING).exists());
        let restored = f.js("restore")?;
        f.verify_originals()?;
        assert_eq!(restored["backup"], false);
        f.compare(&restored)?;
    }
    Ok(())
}

#[test]
fn independent_profile_recovers_local_files_but_does_not_adopt_another_profiles_records()
-> Result<()> {
    let mut f = Fixture::new()?;
    f.js("deploy")?;
    let overlay = f.js("overlay-install")?;
    let old = f.profile.clone();
    let evidence = [
        old.join("library.json"),
        old.join("history.jsonl"),
        f.library().profile_file(&f.game)?,
        Review::new(&old).file(&f.game)?,
    ];
    let before = evidence
        .iter()
        .map(fs::read)
        .collect::<std::io::Result<Vec<_>>>()?;
    f.profile = f.tmp.path().join("NeuralFrame-Native");
    fs::create_dir(&f.profile)?;
    assert!(locations::tracked(&f.profile, &[])?.is_empty());
    assert!(f.overlays().installed_records()?.is_empty());
    assert!(items(&f.settings()?["manual"]).is_empty());
    assert!(f.library().game_profile(&f.game)?["policies"] == json!({}));
    let manual = [json!({"dir":f.game})];
    let known = locations::collect(&f.profile, &manual, &[])?;
    let targets = locations::candidates(&known, &[]);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["gameFiles"], true);
    assert!(items(&targets[0]["overlays"]).is_empty());
    let scan = inspection::scan_game(&f.game, None);
    assert_eq!(scan["install"]["route"], "native");
    f.restore()?;
    f.verify_originals()?;
    assert!(super::path(&overlay["file"]).exists());
    for (file, bytes) in evidence.iter().zip(before) {
        assert_eq!(fs::read(file)?, bytes);
    }
    Ok(())
}

#[test]
fn original_layout_without_prefix_or_hash_restores_from_a_local_v1_receipt() -> Result<()> {
    let f = Fixture::new()?;
    let backup = f.game.join("_DLSS5_Backup");
    let legacy = backup.join("Bin/known.dll");
    fs::create_dir_all(legacy.parent().unwrap())?;
    fs::copy(&f.replaced, &legacy)?;
    fs::write(&f.replaced, DEPLOYED)?;
    fs::create_dir_all(f.added.parent().unwrap())?;
    fs::write(&f.added, "managed")?;
    let m = json!({
        "version":1,"route":"native","game":{"dir":f.game,"exe":"Bin\\Example.exe","api":"dxgi"},
        "date":"2023-03-10T12:34:56.789Z",
        "replaced":[{"rel":"Bin\\known.dll","version":"1.0.0.0"}],
        "added":["Bin\\extra\\managed.ini"]
    });
    components::write_json(&f.game.join(MANIFEST), &m)?;
    f.compare(&f.js("inspect")?)?;
    f.restore()?;
    f.verify_originals()?;
    assert_eq!(fs::read_to_string(&legacy)?, ORIGINAL);
    Ok(())
}

#[test]
fn owned_vulkan_registration_requires_the_original_profile_before_touching_game_files() -> Result<()>
{
    let f = Fixture::new()?;
    f.js("deploy")?;
    let file = f.game.join(MANIFEST);
    let mut manifest = components::read_json(&file, Value::Null)?;
    let layer = f.profile.join("reshade-vulkan");
    let users = layer.join("installs.json");
    components::write_json(
        &users,
        &json!({"version":1,"games":[f.game,f.tmp.path().join("other")]}),
    )?;
    manifest["vulkanLayer"] =
        json!({"dir":layer,"manifest":layer.join("ReShade64.json"),"owned":true,"global":true});
    components::write_json(&file, &manifest)?;
    let before = fs::read(&users)?;
    let independent = f.tmp.path().join("NeuralFrame-Native");
    fs::create_dir(&independent)?;
    let mut preview = Transaction::begin_restore(&f.game, true)?;
    let error = restore::run(&mut preview, &independent, &mut |_| {}).unwrap_err();
    assert_eq!(
        crate::review::response(&error)["code"],
        "errUnsafeTarget",
        "{error}"
    );
    assert_eq!(preview.read(&f.replaced)?, DEPLOYED.as_bytes());
    let mut owned = Transaction::begin_restore(&f.game, true)?;
    assert_eq!(f.restore_in(&mut owned)?["ok"], true);
    assert_eq!(owned.read(&f.replaced)?, ORIGINAL.as_bytes());
    assert_eq!(fs::read(&users)?, before);
    assert_eq!(fs::read_to_string(&f.replaced)?, DEPLOYED);
    assert!(!f.game.join(PENDING).exists());
    Ok(())
}

#[test]
fn cache_purge_after_a_reset_preserves_js_installed_and_rollback_packages() -> Result<()> {
    use crate::components::cache;
    let f = Fixture::new()?;
    f.js("deploy")?;
    let packages = f.js("cache-seed")?;
    let lib = f.library();
    let state = f.settings()?;
    let folders = history::known_folders(&state, &[]);
    // Only the legacy game-local manifest remains as deployment evidence.
    fs::remove_file(lib.profile_file(&f.game)?)?;
    fs::remove_file(Review::new(&f.profile).file(&f.game)?)?;
    History::new(&f.profile).clear()?;
    locations::remember_backups(&f.profile, &folders, &state)?;
    fs::remove_file(f.profile.join("library.json"))?;
    let context = cache::Context {
        tracked: locations::tracked(&f.profile, &[])?,
        ..Default::default()
    };
    assert_eq!(context.tracked, vec![f.game.clone()]);
    let overview = cache::operation(&lib, &context, &Value::Null, false)?;
    assert_eq!(overview["cache"], f.js("cache-probe")?);
    let removed = cache::operation(&lib, &context, &Value::Null, true)?;
    assert_eq!(removed["removedPackages"], 1, "{removed}");
    assert_eq!(removed["cache"], f.js("cache-probe")?);
    for index in [0, 1] {
        lib.verify(&packages[index])?;
    }
    assert!(!lib.directory(&packages[2])?.exists());
    f.restore()?;
    f.verify_originals()?;
    Ok(())
}
