use super::*;
use crate::storage::{backend, restore, transaction::MANIFEST};

#[test]
fn runtimes_are_ordered_and_conflicting_selections_rejected() {
    let mut settings = config::defaults();
    assert_eq!(selected(&settings).unwrap(), vec!["fg"]);
    settings["upscaling"] = json!("nis");
    assert!(selected(&settings).unwrap().is_empty());
    settings["runtimeFiles"] = json!(["sr", "fg"]);
    assert_eq!(selected(&settings).unwrap(), vec!["fg", "sr"]);
    for bad in [json!("fg"), json!(["fg", "fg"]), json!(["other"])] {
        settings["runtimeFiles"] = bad;
        assert!(selected(&settings).is_err());
    }
    settings["mfgMode"] = json!("x3");
    settings["runtimeFiles"] = json!(["sr"]);
    assert!(selected(&settings).is_err());
}

#[test]
fn existing_external_loader_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("version.dll"), b"third party").unwrap();
    let mut tx = Transaction::begin(root, true).unwrap();
    assert_eq!(
        choose_proxy(&mut tx, root, &Value::Null).unwrap(),
        "dinput8.dll"
    );
    assert!(!tx.notices.is_empty());
    fs::create_dir(root.join("plugins")).unwrap();
    fs::write(root.join("plugins/RTX-Unlocker.asi"), b"other tool").unwrap();
    assert!(conflicts(&tx, root, &Owned::new()).is_err());
}

#[test]
#[ignore = "requires a complete NEURALFRAME_TEST_PAYLOAD_DIR"]
fn retains_proxy_releases_selected_files_and_preserves_reused_files() {
    let payload = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Game");
    let profile = temp.path().join("Profile");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir(&profile).unwrap();
    let exe = root.join("Game.exe");
    let sr = root.join("nvngx_dlss.dll");
    fs::write(&exe, b"stub").unwrap();
    fs::write(root.join("version.dll"), b"third party").unwrap();
    fs::copy(
        payload.join("enhanced/streamline-2.14.16/nvngx_dlss.dll"),
        &sr,
    )
    .unwrap();
    let original = sha256(&sr).unwrap();
    let target = json!({"path":exe,"rel":"Game.exe","api":"dxgi","apiLabel":"DirectX 12","bitness":64,"hasNativeFg":false,"hasNativeDlss":true});
    let scan = json!({"chosen":target,"exeCandidates":[target]});
    let mut settings = config::defaults();
    settings["runtimeFiles"] = json!(["sr", "fg"]);
    let mut options = json!({"route":"encore","api":"dxgi","apiLabel":"DirectX 12","exePath":exe,"gpuName":"NVIDIA GeForce RTX 5080","payloadDir":payload,"userDataDir":profile,"encoreSettings":settings});
    let mut preview = Transaction::begin(&root, true).unwrap();
    let expected = backend::install(&mut preview, &scan, &options, &mut |_| {}).unwrap();
    assert_eq!(expected["encore"]["proxy"], "dinput8.dll");
    assert_eq!(
        expected["encore"]["reusedFiles"]["nvngx_dlss.dll"],
        original
    );
    assert!(!root.join(MANIFEST).exists());
    let mut tx = Transaction::begin(&root, false).unwrap();
    let live = backend::install(&mut tx, &scan, &options, &mut |_| {}).unwrap();
    tx.commit().unwrap();
    assert_eq!(live["encore"]["files"], expected["encore"]["files"]);
    assert!(root.join("sl.interposer.dll").exists());
    let status = inspect(&root, &scan, &live, Some(&profile));
    assert_eq!(status["filesPresent"], true);
    assert_eq!(status["settings"]["runtimeFiles"], json!(["fg", "sr"]));
    let doc = root.join(CONFIG);
    let input = fs::read_to_string(&doc).unwrap();
    fs::write(&doc, format!("// preserve user comments\n{input}")).unwrap();
    options["encoreSettings"]["runtimeFiles"] = json!([]);
    options["encoreSettings"]["upscaling"] = json!("off");
    let mut tx = Transaction::begin(&root, false).unwrap();
    let current = backend::install(&mut tx, &scan, &options, &mut |_| {}).unwrap();
    tx.commit().unwrap();
    assert_eq!(current["encore"]["proxy"], "dinput8.dll");
    assert!(!root.join("sl.interposer.dll").exists());
    assert!(
        fs::read_to_string(&doc)
            .unwrap()
            .contains("preserve user comments")
    );
    assert_eq!(sha256(&sr).unwrap(), original);
    let mut tx = Transaction::begin_restore(&root, false).unwrap();
    restore::run(&mut tx, &profile, &mut |_| {}).unwrap();
    tx.commit().unwrap();
    assert!(!root.join(MANIFEST).exists());
    assert_eq!(fs::read(root.join("version.dll")).unwrap(), b"third party");
    assert_eq!(sha256(&sr).unwrap(), original);
    assert!(!root.join("dinput8.dll").exists());
}
