use super::*;

const FOLDER: &str = "_DLSS5_Backup/.transactions/ab-12";
const ORIGINAL: &str = "_DLSS5_Backup/bin/addon.dll";
const DLL: &str = "bin/addon.dll";
const CHECKPOINT_ID: &str = "restore-ab-12";

fn put(root: &Path, rel: &str, bytes: &[u8]) -> String {
    let path = child(root, rel).unwrap();
    ensure_parent(&path).unwrap();
    fs::write(&path, bytes).unwrap();
    sha256(&path).unwrap()
}

fn capture_state(root: &Path, rels: &[&str]) -> Value {
    let mut files = vec![];
    let mut dirs = vec![];
    for rel in [MANIFEST].into_iter().chain(rels.iter().copied()) {
        let capture = capture(root, rel, FOLDER, files.len() as u32, None).unwrap();
        files.push(capture["entry"].clone());
        dirs.extend_from_slice(list(&capture["missing"]).unwrap());
    }
    json!({"version":2,"folder":FOLDER,"files":files,"dirs":dirs})
}

fn save(root: &Path, state: &Value) {
    publish_json(&child(root, PENDING).unwrap(), state).unwrap();
}

fn receipt(root: &Path, archive: bool) -> (Value, String) {
    let hash = put(root, ORIGINAL, b"original");
    let receipt = json!({
        "version":1, "game":{"exe":"bin/Game.exe"},
        "replaced":[{"rel":DLL,"originalSha256":hash}],
        "added":["bin/feature.asi"]
    });
    let rel = if archive {
        "_DLSS5_Backup/manifest.json.done-23"
    } else {
        MANIFEST
    };
    let manifest_hash = put(root, rel, &serde_json::to_vec(&receipt).unwrap());
    (
        json!({"rel":DLL,"backup":ORIGINAL,"sha256":hash}),
        manifest_hash,
    )
}

#[test]
fn validate_all_slots_before_any_change_and_keep_unrelated_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, DLL, b"first original");
    put(root, "second.ini", b"second original");
    let state = capture_state(root, &[DLL, "second.ini"]);
    put(root, DLL, b"first changed");
    put(root, "second.ini", b"second changed");
    let marker = format!("{FOLDER}/user-marker");
    put(root, &marker, b"other");
    let mut invalid = state.clone();
    invalid["files"][2]["rel"] = json!(r"BIN\ADDON.DLL");
    save(root, &invalid);
    let options = RecoveryOptions {
        verify_rollback: true,
        ..Default::default()
    };
    assert!(matches!(
        recover(root, &options, CHECKPOINT_ID),
        Err(Invalid)
    ));
    let slot = format!("{FOLDER}/1.bin");
    save(root, &state);
    put(root, &slot, b"incorrect original");
    assert!(matches!(
        recover(root, &options, CHECKPOINT_ID),
        Err(JournalError::Interrupted(_))
    ));
    fs::remove_file(root.join(&slot)).unwrap();
    assert!(matches!(
        recover(root, &options, CHECKPOINT_ID),
        Err(JournalError::Interrupted(_))
    ));
    assert_eq!(
        fs::read(root.join("second.ini")).unwrap(),
        b"second changed"
    );
    put(root, &slot, b"first original");
    let result = recover(root, &options, CHECKPOINT_ID).unwrap();
    assert_eq!(result["count"], 3);
    assert_eq!(fs::read(root.join(DLL)).unwrap(), b"first original");
    assert_eq!(
        fs::read(root.join("second.ini")).unwrap(),
        b"second original"
    );
    cleanup(root, FOLDER, 3).unwrap();
    assert_eq!(fs::read(root.join(marker)).unwrap(), b"other");
    assert!(root.join(PENDING).is_file());
}

#[test]
fn restart_cannot_suppress_rollback_with_unwritten_keys() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut state = capture_state(root, &[DLL]);
    let name = key(&root.join(DLL).components().collect::<PathBuf>());
    state["unwritten"] = json!([name]);
    save(root, &state);
    put(root, DLL, b"created by another process");
    let options = RecoveryOptions {
        unwritten: HashSet::from([name]),
        ..Default::default()
    };
    recover(root, &options, CHECKPOINT_ID).unwrap();
    assert!(root.join(DLL).is_file());
    let options = RecoveryOptions {
        preserve: true,
        ..Default::default()
    };
    recover(root, &options, CHECKPOINT_ID).unwrap();
    assert!(!root.join(DLL).exists());
    assert!(!root.join("bin").exists());
    let copies = root.join(RECOVERY).join("ab-12");
    assert_eq!(fs::read_dir(copies).unwrap().count(), 1);
}

#[test]
fn version_one_reuses_recovery_copies_and_avoids_user_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, DLL, b"before");
    let mut state = capture_state(root, &[DLL]);
    state["version"] = json!(1);
    state["files"][1].as_object_mut().unwrap().remove("sha256");
    save(root, &state);
    let hash = put(root, DLL, b"newer");
    let other = format!("{RECOVERY}/ab-12/{hash}/{DLL}");
    put(root, &other, b"also edited");
    let options = RecoveryOptions {
        preserve: true,
        ..Default::default()
    };
    for _ in 0..2 {
        put(root, DLL, b"newer");
        recover(root, &options, CHECKPOINT_ID).unwrap();
        assert_eq!(fs::read(root.join(DLL)).unwrap(), b"before");
    }
    let copies = root.join(RECOVERY).join("ab-12");
    assert_eq!(fs::read_dir(&copies).unwrap().count(), 2);
    assert_eq!(fs::read(root.join(other)).unwrap(), b"also edited");
    assert_eq!(
        fs::read(copies.join(format!("{hash}-1/{DLL}"))).unwrap(),
        b"newer"
    );
}

#[test]
fn external_commit_needs_unchanged_receipt_and_permanent_originals() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut state = capture_state(root, &[DLL]);
    receipt(root, false);
    put(root, DLL, b"installed");
    let details = handoff(root, None).unwrap();
    state["phase"] = json!("external-commit");
    for name in ["manifestSha256", "originalSha256"] {
        state[name] = details[name].clone();
    }
    save(root, &state);
    let recovery = recover(root, &Default::default(), CHECKPOINT_ID).unwrap();
    assert_eq!(recovery["external"], state);
    assert_eq!(fs::read(root.join(DLL)).unwrap(), b"installed");
    assert!(handoff(root, Some(&state)).is_ok());
    put(root, ORIGINAL, b"altered original");
    assert!(handoff(root, Some(&state)).is_err());
    put(root, ORIGINAL, b"original");
    put(root, MANIFEST, b"altered receipt");
    assert!(handoff(root, Some(&state)).is_err());
}

#[test]
fn interrupted_restores_are_bound_to_their_owner_and_copies() {
    for archive in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (bound, manifest_hash) = receipt(root, archive);
        let deployed = put(root, DLL, b"deployed");
        let mut state = capture_state(root, &[DLL]);
        state["files"][1]["expected"] = bound["sha256"].clone();
        if archive {
            state["archiveRestore"] = json!({
                "name":"manifest.json.done-23","sha256":manifest_hash,"originals":[bound]
            });
        } else {
            state["restoreOriginals"] = json!([bound]);
        }
        save(root, &state);
        assert_eq!(
            previous_executable(root).unwrap(),
            Some(root.join("bin").join("Game.exe"))
        );
        put(root, DLL, b"original");
        put(root, ORIGINAL, b"corrupted");
        let options = RecoveryOptions {
            for_restore: true,
            verify_rollback: true,
            ..Default::default()
        };
        assert!(recover(root, &options, CHECKPOINT_ID).is_err());
        assert_eq!(fs::read(root.join(DLL)).unwrap(), b"original");
        assert!(read_checkpoint(root).unwrap().is_none());
        put(root, ORIGINAL, b"original");
        assert!(recover(root, &options, "restore-../bad").is_err());
        let outcome = recover(root, &options, CHECKPOINT_ID).unwrap();
        let checkpoint = &outcome["result"]["restoreCheckpoint"];
        assert_eq!(verify_checkpoint(root).unwrap().as_ref(), Some(checkpoint));
        assert_eq!(checkpoint["originals"][0]["deployedSha256"], deployed);
        assert_eq!(fs::read(root.join(DLL)).unwrap(), b"deployed");
        let mut altered = checkpoint.clone();
        altered["originals"][0]["preserved"] = json!(ORIGINAL);
        assert!(remove_copies(root, &altered).is_err());
        assert_eq!(fs::read(root.join(ORIGINAL)).unwrap(), b"original");
        let copies = root.join(RECOVERY).join(CHECKPOINT_ID);
        let neighbor = copies.join("unrelated.ini");
        fs::write(&neighbor, b"untouched").unwrap();
        remove_copies(root, checkpoint).unwrap();
        assert_eq!(fs::read_dir(copies).unwrap().count(), 1);
        assert_eq!(fs::read(neighbor).unwrap(), b"untouched");
    }
}
