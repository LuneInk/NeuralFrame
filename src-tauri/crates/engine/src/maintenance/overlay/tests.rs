use super::*;

// Header-only fixtures cannot run. The JS importer also restricts itself
// to the 64 DOS bytes and the 24-byte COFF header.
fn fixture(file: &Path, bits: u64, tag: u8) -> Result<()> {
    let mut data = vec![0; 128];
    data[..2].copy_from_slice(b"MZ");
    data[60] = 64;
    data[64..66].copy_from_slice(b"PE");
    data[68..70].copy_from_slice(if bits == 64 {
        &[0x64, 0x86]
    } else {
        &[0x4c, 0x01]
    });
    if !basename(file).ends_with(".exe") {
        data[87] = 0x20;
    }
    data[127] = tag;
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, data)?;
    Ok(())
}
#[test]
fn short_directory_names_keep_receipts_and_respect_protected_roots() -> Result<()> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    let tmp = tempfile::tempdir()?;
    let base = tmp.path().join("Overlay test with spaces");
    fs::create_dir(&base)?;
    let long = real_path(&base).unwrap();
    let input: Vec<u16> = long.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut output = vec![0; 32768];
    // SAFETY: both lengths are in UTF-16 units, input includes its terminator.
    let n = unsafe { GetShortPathNameW(input.as_ptr(), output.as_mut_ptr(), output.len() as u32) }
        as usize;
    assert!(n > 0 && n < output.len());
    // On volumes without 8.3 aliases this is the original directory.
    let short = PathBuf::from(std::ffi::OsString::from_wide(&output[..n]));
    assert_eq!(recorded_directory(&short).as_deref(), Some(short.as_path()));
    let profile = short.join("profile");
    let builtin = short.join("panel.addon64");
    let exe = short.join("game/launch.exe");
    fixture(&builtin, 64, 1)?;
    fixture(&exe, 64, 0)?;
    for (base, target) in [(&long, &short), (&short, &long)] {
        let lib = Library::new(&profile, &builtin, std::slice::from_ref(base));
        let err = lib
            .install("builtin", &target.join("game/launch.exe"))
            .unwrap_err();
        assert!(err.to_string().contains("cannot be overlay targets"));
    }
    let lib = Library::new(&profile, &builtin, &[]);
    let record = lib.install("builtin", &exe)?;
    assert_eq!(record["directory"], json!(short.join("game")));
    assert_eq!(
        record["id"],
        installation_id(&short.join("game"), text(&record["sha256"]))
    );
    lib.validate_for_restore(&record)?;
    lib.uninstall(text(&record["id"]))?;
    assert!(!path(&record["file"]).exists());
    assert!(lib.installed_records()?.is_empty());
    Ok(())
}

#[test]
fn junctions_are_not_short_directory_names() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("Actual profile");
    let link = tmp.path().join("PROFILE~1");
    fs::create_dir(&root)?;
    let created = std::process::Command::new("node")
        .env_remove("NODE_OPTIONS")
        .args([
            "-e",
            "require('node:fs').symlinkSync(process.argv[1], process.argv[2], 'junction')",
        ])
        .arg(&root)
        .arg(&link)
        .status()?;
    assert!(created.success());
    assert_ne!(recorded_directory(&link).as_deref(), Some(link.as_path()));
    assert!(directory(&link.join("entries")).is_err());
    assert!(!root.join("entries").exists());
    Ok(())
}

#[test]
fn imports_repair_metadata_and_never_claim_untracked_or_modified_files() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let builtin = root.join("builtin.addon64");
    let lib = Library::new(&root.join("profile"), &builtin, &[]);
    assert_eq!(lib.list()?["overlays"][0]["ready"], false);
    let source = root.join("panel.addon32");
    fixture(&source, 32, 7)?;
    let entry = lib.add(&source)?;
    let id = text(&entry["id"]);
    let exe = root.join("game/launch.exe");
    fixture(&exe, 64, 0)?;
    assert!(
        lib.install(id, &exe)
            .unwrap_err()
            .to_string()
            .contains("do not match")
    );
    fixture(&exe, 32, 0)?;
    let stored = lib.resolve(id)?;
    fs::write(path(&stored["file"]), b"bad")?;
    assert_eq!(lib.list()?["overlays"][1]["ready"], false);
    assert!(lib.install(id, &exe).is_err());
    lib.add(&source)?;
    let dest = destination(exe.parent().unwrap(), id, 32);
    fs::copy(&source, &dest)?;
    assert!(lib.install(id, &exe).is_err());
    assert!(dest.exists());
    fs::remove_file(&dest)?;
    let installed = lib.install(id, &exe)?;
    assert_eq!(installed, lib.install(id, &exe)?);
    assert!(lib.remove(id).is_err());
    let record_id = text(&installed["id"]);
    let record_file = lib.receipt(record_id);
    let mut receipt: Value = serde_json::from_slice(&fs::read(&record_file)?)?;
    receipt["file"] = json!(source);
    fs::write(&record_file, serde_json::to_vec(&receipt)?)?;
    assert_eq!(path(&lib.installation(record_id)?["file"]), dest);
    fixture(&dest, 32, 8)?;
    assert!(lib.uninstall(record_id).is_err());
    assert!(lib.install(id, &exe).is_err());
    assert!(dest.exists() && record_file.exists());
    fs::copy(&source, &dest)?;
    lib.uninstall(record_id)?;
    assert!(!record_file.exists() && !dest.exists());
    lib.remove(id)?;
    assert!(source.exists());
    assert_eq!(items(&lib.list()?["overlays"]).len(), 1);
    Ok(())
}
#[test]
fn preview_rollback_commit_and_update_preserve_ownership() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let profile = temp.path().join("profile");
    let root = temp.path().join("game");
    let exe = root.join(r"Bin\Game.exe");
    let builtin = temp.path().join("builtin.addon64");
    let lib = Library::new(&profile, &builtin, &[]);
    fixture(&builtin, 64, 1)?;
    fixture(&exe, 64, 0)?;
    let target = json!({"bitness":64,"api":"dxgi","apiLabel":"DirectX 11","path":exe});
    assert!(prepare(&profile, &builtin, &target, "optiscaler").is_err());
    let plan = prepare(&profile, &builtin, &target, "native")?;
    let file = path(&plan["file"]);
    for (preview, commit) in [(true, true), (false, false), (false, true)] {
        let mut tx = Transaction::begin(&root, preview)?;
        let mut manifest = tx.begin_manifest(&exe, "dxgi", false)?;
        manifest["route"] = json!("native");
        attach(&mut tx, &profile, &target, &mut manifest, &plan)?;
        assert!(tx.exists(file));
        assert_eq!(tx.digest(file)?, plan["entry"]["sha256"]);
        assert!(!lib.installs().exists());
        assert_eq!(file.exists(), !preview);
        if commit {
            tx.commit()?
        } else {
            tx.rollback()?
        }
        assert_eq!(file.exists(), commit && !preview);
        assert_eq!(
            lib.installed_records()?.len(),
            usize::from(commit && !preview)
        );
    }
    fixture(&builtin, 64, 2)?;
    let next = prepare(&profile, &builtin, &target, "feeder")?;
    assert_eq!(items(&next["previous"]).len(), 1);
    let mut tx = Transaction::begin(&root, false)?;
    let mut manifest = tx.read_json(&root.join(storage::transaction::MANIFEST))?;
    let original = root.join("known.dll");
    fs::write(&original, b"original")?;
    tx.write_tracked(
        &mut manifest,
        &original,
        b"deployed",
        &json!({"kind":"runtime"}),
    )?;
    attach(&mut tx, &profile, &target, &mut manifest, &next)?;
    assert_eq!(items(&manifest["added"]).len(), 1);
    tx.commit()?;
    let rows = lib.installed_records()?;
    assert_eq!(rows.len(), 1);
    assert!(!file.exists());
    let new = path(&next["file"]);
    assert!(new.exists());
    assert_eq!(rows[0]["file"], next["file"]);
    for preview in [true, false] {
        lib.validate_for_restore(&rows[0])?;
        let mut remove = Transaction::begin_restore(&root, preview)?;
        let result = storage::restore::run(&mut remove, &profile, &mut |_| {})?;
        assert_eq!(result["finishRestore"], true);
        lib.stage_removal(&mut remove, &rows[0])?;
        assert_eq!(remove.read(&original)?, b"original");
        assert!(!remove.exists(new));
        remove.commit()?;
        assert_eq!(lib.installed_records()?.len(), usize::from(preview));
        assert_eq!(root.join(storage::transaction::MANIFEST).exists(), preview);
        assert_eq!(new.exists(), preview);
        if preview {
            assert_eq!(fs::read(&original)?, b"deployed");
        }
    }
    assert_eq!(fs::read(original)?, b"original");
    assert!(!storage::restore::has_pending_recovery(&root));
    assert!(!new.exists() && lib.installed_records()?.is_empty());
    Ok(())
}
#[test]
fn preserve_existing_feeder_values_and_fill_only_missing_keys() {
    let existing = "  work_UPSCALE = 1  \n";
    let expected = "  work_UPSCALE = 1\r\nwork_sharpness=0.3\r\n";
    assert_eq!(complete_feeder_config(existing), expected);
    assert_eq!(complete_feeder_config(expected), expected);
}

#[test]
fn reviewed_reset_handles_standalone_overlay_without_a_game_manifest() -> Result<()> {
    use crate::review::{Hooks, Review, Sessions};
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
    let temp = tempfile::tempdir()?;
    let profile = temp.path().join("profile");
    let root = temp.path().join("game");
    let exe = root.join("Game.exe");
    let builtin = temp.path().join("builtin.addon64");
    let lib = Library::new(&profile, &builtin, &[]);
    fixture(&builtin, 64, 1)?;
    fixture(&exe, 64, 0)?;
    let record = lib.install("builtin", &exe)?;
    let file = path(&record["file"]);
    let store = Review::new(&profile);
    let request = json!({"kind":"restore"});
    let sessions = Sessions::default();
    let work = |_: &Value, tx: &mut Transaction| -> Result<Value> {
        lib.validate_for_restore(&record)?;
        store.assert_unlocked_within(&root)?;
        lib.stage_removal(tx, &record)?;
        Ok(json!({"ok":true}))
    };
    let plan = store.plan_reviewed(&root, &request, &Offline, work)?;
    assert!(file.exists());
    assert_eq!(lib.installed_records()?.len(), 1);
    assert!(items(&plan["conflicts"]).is_empty(), "{plan}");
    fixture(file, 64, 2)?;
    let changed = store.confirm_reviewed(
        &sessions,
        &root,
        &request,
        &plan["signature"],
        &Offline,
        work,
    )?;
    assert_eq!(changed["ok"], false, "{changed}");
    assert!(file.exists());
    fs::copy(&builtin, file)?;
    let accepted = store.confirm_reviewed(
        &sessions,
        &root,
        &request,
        &plan["signature"],
        &Offline,
        work,
    )?;
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert!(!file.exists());
    assert!(lib.installed_records()?.is_empty());
    assert!(exe.exists());
    assert!(!root.join(storage::transaction::MANIFEST).exists());
    assert!(!root.join(storage::transaction::PENDING).exists());
    Ok(())
}
