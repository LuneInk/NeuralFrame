use super::*;

fn setup() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("游戏");
    fs::create_dir(&root).unwrap();
    let dest = root.join("plugin.asi");
    let source = dir.path().join("payload.asi");
    fs::write(&dest, b"original bytes").unwrap();
    fs::write(&source, b"first deployment").unwrap();
    (dir, root, source, dest)
}

#[test]
fn preview_and_deployment_keep_the_same_initial_backup_across_writes() {
    let (_tmp, root, source, dest) = setup();
    for preview in [true, false] {
        let mut tx = Transaction::begin(&root, preview).unwrap();
        let mut m = tx
            .begin_manifest(&root.join("Game.exe"), "dxgi", false)
            .unwrap();
        let before = tx.digest(&dest).unwrap();
        tx.copy_tracked(
            &mut m,
            &source,
            &dest,
            &json!({
                "expectedBefore":before, "oldVersion":"1.0", "kind":"runtime"
            }),
        )
        .unwrap();
        let backup = original_path(&root, &m, "plugin.asi").unwrap();
        assert_eq!(tx.read(&backup).unwrap(), b"original bytes");
        assert_eq!(tx.read(&dest).unwrap(), b"first deployment");
        let config = root.join("Bin").join("Extra").join("plugin.ini");
        tx.write_tracked(
            &mut m,
            &config,
            b"generated",
            &json!({"expectedBefore":null}),
        )
        .unwrap();
        tx.write_tracked(
            &mut m,
            &dest,
            b"second deployment",
            &json!({"kind":"new","oldVersion":"2.0"}),
        )
        .unwrap();
        assert_eq!(m["replaced"].as_array().unwrap().len(), 1);
        assert_eq!(m["replaced"][0]["kind"], "runtime");
        assert_eq!(m["replaced"][0]["oldVersion"], "1.0");
        assert_eq!(m["addedDirs"], json!(["Bin", "Bin\\Extra"]));
        assert_eq!(tx.read(&backup).unwrap(), b"original bytes");
        assert_eq!(tx.read(&dest).unwrap(), b"second deployment");
        assert_eq!(tx.active_manifest().unwrap().unwrap(), m);
        let changes = tx.changes().unwrap();
        let own = changes
            .iter()
            .find(|row| row["path"] == json!(dest))
            .unwrap();
        assert_eq!(own["before"]["sha256"], before);
        assert_eq!(
            own["after"]["sha256"],
            m["installedFileHashes"]["plugin.asi"]
        );
        assert_eq!(
            tx.read_dir(&root.join("Bin").join("Extra")).unwrap(),
            std::slice::from_ref(&config)
        );
        tx.commit().unwrap();
        assert!(!root.join(PENDING).exists());
        if preview {
            assert!(!root.join(BACKUP).exists());
            assert!(!config.exists());
            assert_eq!(fs::read(&dest).unwrap(), b"original bytes");
        } else {
            assert_eq!(fs::read(&dest).unwrap(), b"second deployment");
            let mut tx = Transaction::begin(&root, false).unwrap();
            let mut next = tx
                .begin_manifest(&root.join("Game.exe"), "dxgi", true)
                .unwrap();
            assert_eq!(next["backupPrefix"], m["backupPrefix"]);
            tx.copy_tracked(&mut next, &source, &dest, &json!({}))
                .unwrap();
            assert_eq!(tx.read(&backup).unwrap(), b"original bytes");
            tx.restore_tracked(&mut next, "plugin.asi").unwrap();
            tx.restore_tracked(&mut next, r"Bin\Extra\plugin.ini")
                .unwrap();
            tx.commit().unwrap();
            assert_eq!(fs::read(&dest).unwrap(), b"original bytes");
            assert!(!config.exists());
        }
    }
}

#[test]
fn never_adopt_or_overwrite_external_changes_on_failure() {
    let (_tmp, root, source, dest) = setup();
    let mut tx = Transaction::begin(&root, false).unwrap();
    let mut m = tx
        .begin_manifest(&root.join("Game.exe"), "dxgi", false)
        .unwrap();
    let stale = json!({"expectedBefore":"a".repeat(64)});
    assert_eq!(
        tx.copy_tracked(&mut m, &source, &dest, &stale)
            .unwrap_err()
            .code(),
        "errPreviewChanged"
    );
    assert!(!root.join(PENDING).exists());
    tx.copy_tracked(&mut m, &source, &dest, &json!({})).unwrap();
    tx.commit().unwrap();
    let backup = original_path(&root, &m, "plugin.asi").unwrap();
    fs::write(&backup, b"tampered").unwrap();
    let mut tx = Transaction::begin(&root, false).unwrap();
    assert!(matches!(
        tx.copy_tracked(&mut m, &source, &dest, &json!({})),
        Err(Invalid)
    ));
    tx.rollback().unwrap();
    assert_eq!(fs::read(&backup).unwrap(), b"tampered");
    fs::remove_file(&backup).unwrap();
    let mut tx = Transaction::begin(&root, false).unwrap();
    assert!(matches!(
        tx.copy_tracked(&mut m, &source, &dest, &json!({})),
        Err(Invalid)
    ));
    tx.rollback().unwrap();
    assert!(!backup.exists());
    assert_eq!(fs::read(dest).unwrap(), b"first deployment");
}

#[test]
fn a_reviewed_snapshot_never_overwrites_edits_made_before_the_first_write() {
    for existing in [true, false] {
        let (_tmp, root, _source, dest) = setup();
        if !existing {
            fs::remove_file(&dest).unwrap();
        }
        let mut tx = Transaction::begin(&root, false).unwrap();
        let before = existing.then(|| tx.digest(&dest).unwrap());
        tx.bind_reviewed_inputs(
            &[json!({"scope":"game","rel":"plugin.asi","before":{"sha256":before}})],
            &Value::Null,
            &Value::Null,
        )
        .unwrap();
        tx.capture(&dest, None).unwrap();
        fs::write(&dest, b"external").unwrap();
        assert_eq!(
            tx.write(&dest, b"planned").unwrap_err().code(),
            "errPreviewChanged"
        );
        tx.rollback().unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"external");
        assert!(!root.join(PENDING).exists());
    }
}

#[test]
fn reinstalling_a_missing_replacement_requires_its_original_backup() {
    let (_tmp, root, source, dest) = setup();
    let mut tx = Transaction::begin(&root, false).unwrap();
    let mut manifest = tx
        .begin_manifest(&root.join("Game.exe"), "dxgi", false)
        .unwrap();
    tx.copy_tracked(&mut manifest, &source, &dest, &json!({}))
        .unwrap();
    tx.commit().unwrap();
    let backup = original_path(&root, &manifest, "plugin.asi").unwrap();
    fs::remove_file(&dest).unwrap();
    for damaged in [true, false] {
        if damaged {
            fs::write(&backup, b"tampered").unwrap();
        } else {
            fs::remove_file(&backup).unwrap();
        }
        for preview in [true, false] {
            let mut tx = Transaction::begin(&root, preview).unwrap();
            let mut next = tx.active_manifest().unwrap().unwrap();
            assert!(matches!(
                tx.copy_tracked(&mut next, &source, &dest, &json!({})),
                Err(Invalid)
            ));
            tx.rollback().unwrap();
            assert!(!dest.exists());
            assert_eq!(tx.active_manifest().unwrap().unwrap(), manifest);
            assert_eq!(backup.exists(), damaged);
        }
    }
    fs::write(&backup, b"original bytes").unwrap();
    let mut tx = Transaction::begin(&root, false).unwrap();
    tx.copy_tracked(&mut manifest, &source, &dest, &json!({}))
        .unwrap();
    tx.commit().unwrap();
    assert_eq!(fs::read(&backup).unwrap(), b"original bytes");
    assert_eq!(fs::read(&dest).unwrap(), b"first deployment");
}

#[test]
fn first_writer_excludes_competitors_and_unwinding_restores_originals() {
    let (_tmp, root, source, dest) = setup();
    let mut second = Transaction::begin(&root, false).unwrap();
    {
        let mut first = Transaction::begin(&root, false).unwrap();
        first.copy(&source, &dest).unwrap();
        first.write(&dest, b"final").unwrap();
        first
            .write(&root.join("New").join("file.ini"), b"temp")
            .unwrap();
        let marker = fs::read(root.join(PENDING)).unwrap();
        assert!(second.write(&dest, b"conflict").is_err());
        assert_eq!(fs::read(root.join(PENDING)).unwrap(), marker);
        assert!(Transaction::begin(&root, false).is_err());
    }
    assert_eq!(fs::read(dest).unwrap(), b"original bytes");
    assert!(!root.join(PENDING).exists());
    assert!(!root.join("New").exists());
}

#[test]
fn post_commit_failure_retains_the_external_handoff() {
    let (_tmp, root, source, dest) = setup();
    let mut tx = Transaction::begin(&root, false).unwrap();
    let mut m = tx
        .begin_manifest(&root.join("Game.exe"), "dxgi", false)
        .unwrap();
    tx.copy_tracked(&mut m, &source, &dest, &json!({})).unwrap();
    tx.defer_external("registration", Some("legacy-registry"), || {
        Err(interrupted())
    })
    .unwrap();
    assert!(tx.commit().is_err());
    assert!(tx.rollback().is_err());
    drop(tx);
    let state: Value = serde_json::from_slice(&fs::read(root.join(PENDING)).unwrap()).unwrap();
    assert_eq!(state["phase"], "external-commit");
    assert_eq!(state["cleanup"], json!(["legacy-registry"]));
    assert_eq!(fs::read(dest).unwrap(), b"first deployment");
    assert!(journal::handoff(&root, Some(&state)).is_ok());
}
