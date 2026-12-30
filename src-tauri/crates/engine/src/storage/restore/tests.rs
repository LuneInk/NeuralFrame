use super::*;
use crate::storage::transaction::MANIFEST;
use std::path::PathBuf;

struct Fixture {
    _temp: tempfile::TempDir,
    game: PathBuf,
    profile: PathBuf,
    manifest: Value,
}

impl Fixture {
    fn deploy() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("游戏");
        let profile = temp.path().join("profile");
        fs::create_dir(&game).unwrap();
        fs::create_dir(&profile).unwrap();
        let mut tx = Transaction::begin(&game, false).unwrap();
        let mut manifest = tx
            .begin_manifest(&game.join("Game.exe"), "dxgi", false)
            .unwrap();
        manifest["route"] = json!("native");
        fs::write(game.join("known.dll"), b"original").unwrap();
        for name in ["known.dll", "new.dll"] {
            tx.write_tracked(
                &mut manifest,
                &game.join(name),
                b"deployed",
                &json!({"kind":"runtime"}),
            )
            .unwrap();
        }
        tx.commit().unwrap();
        Self {
            _temp: temp,
            game,
            profile,
            manifest,
        }
    }
    fn preview(&self) -> Result<(Transaction, Value)> {
        let mut tx = Transaction::begin_restore(&self.game, true)?;
        let result = run(&mut tx, &self.profile, &mut |_| {})?;
        Ok((tx, result))
    }
    fn restore(&self) -> Result<Value> {
        let mut tx = Transaction::begin_restore(&self.game, false)?;
        let result = run(&mut tx, &self.profile, &mut |_| {})?;
        tx.commit()?;
        Ok(result)
    }
    fn verify_restored(&self) {
        assert_eq!(fs::read(self.game.join("known.dll")).unwrap(), b"original");
        assert!(!self.game.join("new.dll").exists());
        assert!(!self.game.join(MANIFEST).exists());
        assert!(!has_pending_recovery(&self.game));
    }
    fn with_layer(&self) -> PathBuf {
        let layer = crate::library::moves::vulkan_directory(&self.profile);
        fs::create_dir_all(&layer).unwrap();
        let mut m = self.manifest.clone();
        m["vulkanLayer"] =
            json!({"dir":layer,"manifest":layer.join("ReShade64.json"),"owned":true});
        let mut tx = Transaction::begin(&self.game, false).unwrap();
        tx.save_manifest(&m).unwrap();
        tx.commit().unwrap();
        layer.join("installs.json")
    }
}

#[test]
fn live_then_archived_restore_previews_do_not_mutate_the_game() {
    let fixture = Fixture::deploy();
    let before = fs::read(fixture.game.join(MANIFEST)).unwrap();
    let (preview, answer) = fixture.preview().unwrap();
    assert_eq!(answer["finishRestore"], true);
    assert_eq!(
        preview.read(&fixture.game.join("known.dll")).unwrap(),
        b"original"
    );
    assert!(!preview.exists(&fixture.game.join("new.dll")));
    assert_eq!(
        fs::read(fixture.game.join("known.dll")).unwrap(),
        b"deployed"
    );
    assert_eq!(fs::read(fixture.game.join(MANIFEST)).unwrap(), before);
    assert!(!has_pending_recovery(&fixture.game));
    fixture.restore().unwrap();
    fixture.verify_restored();
    // Simulate residual files left by copying an old installation over the
    // restored folder. Only a matching deployed fingerprint is recoverable.
    fs::write(fixture.game.join("known.dll"), b"deployed").unwrap();
    fs::write(fixture.game.join("new.dll"), b"unrelated").unwrap();
    let (preview, _) = fixture.preview().unwrap();
    assert_eq!(
        preview.read(&fixture.game.join("known.dll")).unwrap(),
        b"original"
    );
    assert_eq!(
        preview.read(&fixture.game.join("new.dll")).unwrap(),
        b"unrelated"
    );
    fixture.restore().unwrap();
    assert_eq!(
        fs::read(fixture.game.join("known.dll")).unwrap(),
        b"original"
    );
    assert_eq!(
        fs::read(fixture.game.join("new.dll")).unwrap(),
        b"unrelated"
    );
}

#[test]
fn invalid_original_or_foreign_registration_stops_before_any_target_change() {
    for foreign in [false, true] {
        let f = Fixture::deploy();
        if foreign {
            let mut m = f.manifest.clone();
            m["legacyRegistry"] = json!({"owned":true,"version":1,"key":"HKCU\\Software\\Other"});
            let mut tx = Transaction::begin(&f.game, false).unwrap();
            tx.save_manifest(&m).unwrap();
            tx.commit().unwrap();
        } else {
            fs::write(
                original_path(&f.game, &f.manifest, "known.dll").unwrap(),
                b"modified",
            )
            .unwrap();
        }
        assert!(f.preview().is_err());
        assert!(f.restore().is_err());
        assert_eq!(fs::read(f.game.join("new.dll")).unwrap(), b"deployed");
        assert_eq!(fs::read(f.game.join("known.dll")).unwrap(), b"deployed");
        assert!(f.game.join(MANIFEST).exists());
        assert!(!has_pending_recovery(&f.game));
    }
}

#[test]
fn interrupted_restore_replays_snapshots_then_consumes_the_checkpoint() {
    let f = Fixture::deploy();
    let mut pending = Transaction::begin_restore(&f.game, false).unwrap();
    run(&mut pending, &f.profile, &mut |_| {}).unwrap();
    pending.interrupt_for_test();
    assert!(f.game.join(PENDING).exists());
    assert!(!f.game.join(MANIFEST).exists());
    let (preview, _) = f.preview().unwrap();
    assert_eq!(
        preview.read(&f.game.join("known.dll")).unwrap(),
        b"original"
    );
    assert!(f.game.join(PENDING).exists());
    assert!(!f.game.join(CHECKPOINT).exists());
    f.restore().unwrap();
    f.verify_restored();
}

#[test]
fn interrupted_first_install_only_reverts_its_own_changes() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let file = root.join("new.dll");
    let mut pending = Transaction::begin(root, false).unwrap();
    let mut m = pending
        .begin_manifest(&root.join("Game.exe"), "dxgi", false)
        .unwrap();
    pending
        .write_tracked(&mut m, &file, b"new", &json!({}))
        .unwrap();
    pending.interrupt_for_test();
    for preview in [true, false] {
        let mut tx = Transaction::begin_restore(root, preview).unwrap();
        let answer = run(&mut tx, root, &mut |_| {}).unwrap();
        assert_eq!(answer["finishRestore"], true);
        assert!(answer["inventoryManifest"].is_null());
        tx.commit().unwrap();
        assert_eq!(file.exists(), preview);
        assert_eq!(root.join(PENDING).exists(), preview);
    }
}

#[test]
fn partial_shared_detach_leaves_a_retryable_receipt_and_never_deregisters_another_game() {
    let f = Fixture::deploy();
    let file = f.with_layer();
    fs::write(&file, b"broken").unwrap();
    assert!(f.restore().is_err());
    let m: Value = serde_json::from_slice(&fs::read(f.game.join(MANIFEST)).unwrap()).unwrap();
    assert_eq!(m["restorePhase"], "detach-vulkan");
    assert_eq!(fs::read(f.game.join("known.dll")).unwrap(), b"original");
    let other = f.game.with_file_name("another");
    let owners = json!({"version":1,"games":[&f.game,&other]});
    fs::write(&file, serde_json::to_vec(&owners).unwrap()).unwrap();
    let (tx, _) = f.preview().unwrap();
    assert_eq!(tx.read_json(&file).unwrap()["games"], json!([&other]));
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&file).unwrap()).unwrap(),
        owners
    );
    f.restore().unwrap();
    f.verify_restored();
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&file).unwrap()).unwrap()["games"],
        json!([other])
    );
}

#[test]
fn restore_selection_cleanup_is_rolled_back_when_preference_writes_fail() {
    use crate::{
        components::{Library, write_json},
        review::managed::clear_choices,
    };
    let f = Fixture::deploy();
    let lib = Library::new(&f.profile, &f.profile);
    let mut profile = lib.game_profile(&f.game).unwrap();
    profile["selected"] = json!({"dlss-nr":"a".repeat(64)});
    profile["policies"] = json!({"optiscaler":{"mode":"recommended"}});
    write_json(&lib.profile_file(&f.game).unwrap(), &profile).unwrap();
    let selected = profile["selected"].clone();
    let mut preview = Transaction::begin_restore(&f.game, true).unwrap();
    run_with_finish(&mut preview, &f.profile, &mut |_| {}, |_| {
        panic!("preview must not invoke cleanup")
    })
    .unwrap();
    preview.commit().unwrap();
    assert_eq!(lib.game_profile(&f.game).unwrap()["selected"], selected);
    let lib_copy = lib.clone();
    let mut tx = Transaction::begin_restore(&f.game, false).unwrap();
    run_with_finish(&mut tx, &f.profile, &mut |_| {}, move |tx| {
        clear_choices(&lib_copy, tx)?;
        assert!(
            !lib_copy.game_profile(tx.root())?["selected"]
                .as_object()
                .unwrap()
                .is_empty()
        );
        anyhow::bail!("simulated library.json failure")
    })
    .unwrap();
    assert!(tx.commit().is_err());
    assert!(tx.rollback_available());
    tx.rollback().unwrap();
    assert_eq!(lib.game_profile(&f.game).unwrap()["selected"], selected);
    assert_eq!(fs::read(f.game.join("known.dll")).unwrap(), b"deployed");
    assert!(f.game.join(MANIFEST).exists());
    let lib_copy = lib.clone();
    let mut tx = Transaction::begin_restore(&f.game, false).unwrap();
    run_with_finish(&mut tx, &f.profile, &mut |_| {}, move |tx| {
        clear_choices(&lib_copy, tx)
    })
    .unwrap();
    tx.commit().unwrap();
    f.verify_restored();
    let saved = lib.game_profile(&f.game).unwrap();
    assert_eq!(saved["selected"], json!({}));
    assert_eq!(saved["policies"], json!({}));
}

#[test]
fn selection_cleanup_runs_only_in_the_final_shared_detach_transaction() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let f = Fixture::deploy();
    let file = f.with_layer();
    let calls = Arc::new(AtomicUsize::new(0));
    fs::write(&file, b"broken").unwrap();
    let run_restore = || {
        let mut tx = Transaction::begin_restore(&f.game, false).unwrap();
        tx.reviewed_restore_choices = json!({"selected":{"optiscaler":"reviewed"}});
        let observed = calls.clone();
        run_with_finish(&mut tx, &f.profile, &mut |_| {}, move |tx| {
            assert!(!tx.exists(&tx.safe(MANIFEST)?));
            assert_eq!(
                tx.reviewed_restore_choices["selected"]["optiscaler"],
                "reviewed"
            );
            observed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
        tx.commit()
    };
    assert!(run_restore().is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    fs::write(
        &file,
        serde_json::to_vec(&json!({"version":1,"games":[&f.game,f.game.with_file_name("other")]}))
            .unwrap(),
    )
    .unwrap();
    run_restore().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    f.verify_restored();
}
