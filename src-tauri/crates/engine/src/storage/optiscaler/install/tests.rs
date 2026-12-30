use super::*;
use crate::storage::{backend, restore, transaction::MANIFEST};
use std::{fs, sync::atomic::AtomicBool};

#[test]
fn conflicting_foreign_hook_and_plugins_are_always_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let exe = root.join("Game.exe");
    fs::write(&exe, b"stub").unwrap();
    let tx = Transaction::begin(root, true).unwrap();
    let release = release_for("0.10.17");
    for rel in [
        "Other.asi",
        "dxgi.dll",
        "OptiScaler.ini",
        "OptiScaler/plugins/extra.dll",
    ] {
        let dest = root.join(rel);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, b"foreign").unwrap();
        let err = check_conflicts(&tx, &exe, &Value::Null, "dxgi", release).unwrap_err();
        assert_eq!(crate::review::response(&err)["code"], "errOptiConflict");
        assert_eq!(fs::read(&dest).unwrap(), b"foreign");
        fs::remove_file(&dest).unwrap();
    }
    assert!(check_conflicts(&tx, &exe, &Value::Null, "dxgi", release).is_ok());
}

#[test]
fn nr_defaults_and_output_bridges_follow_the_build() {
    let before = "[Upscalers]\nDx12Upscaler=fsr21\nDx11Upscaler=unsupported\nVulkanUpscaler=dlss\n";
    let file = Path::new(r"D:\Game\game.exe");
    let configured = configure(before, file, true, true, release_for("0.10.17"));
    assert_eq!(ini::get(&configured, "DlssNr", "Enabled"), Some("false"));
    assert_eq!(
        ini::get(&configured, "Plugins", "LoadAsiPlugins"),
        Some("true")
    );
    assert_eq!(
        ini::get(&configured, "ProcessFilter", "TargetProcessName"),
        Some("game.exe")
    );
    assert_eq!(
        ini::get(&configured, "Upscalers", "Dx12Upscaler"),
        Some("fsr21")
    );
    assert_eq!(
        ini::get(&configured, "Upscalers", "Dx11Upscaler"),
        Some("ffx_12")
    );
}

#[test]
#[ignore = "requires the upstream OptiScaler archive under NEURALFRAME_TEST_REFERENCE_DIR"]
fn install_settings_reinstall_and_restore_the_pinned_release() {
    let reference = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_REFERENCE_DIR").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Game");
    let bin = root.join("bin");
    let profile = temp.path().join("Profile");
    let base = profile.join("components/OptiScaler-0.10.17");
    fs::create_dir_all(&base).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let archive = base.with_file_name("OptiScaler-0.10.17.zip");
    fs::copy(reference.join("OptiScaler-NR-v0.10.17.zip"), &archive).unwrap();
    let release = release_for("0.10.17");
    assert_eq!(sha256(&archive).unwrap(), release["sha256"]);
    crate::archive::unpack(&archive, &base, &AtomicBool::new(false)).unwrap();
    assert!(verify_cache(&base, release, "prepare").unwrap());
    assert!(verify_cache(&base, release, "cache").unwrap());
    let exe = bin.join("Game.exe");
    fs::write(&exe, b"stub").unwrap();
    let config = json!({"gameDir":root,"exePath":exe,"route":"optiscaler","api":"dxgi","apiLabel":"DirectX 12","bitness":64,
        "userDataDir":profile,"optiRoot":base,"optiVersion":"0.10.17","source":{"payload":[]}});
    let mut preview = Transaction::begin(&root, true).unwrap();
    check_conflicts(&preview, &exe, &Value::Null, "dxgi", release).unwrap();
    let expected = backend::install(&mut preview, &Value::Null, &config, &mut |_| {}).unwrap();
    assert!(!bin.join("dxgi.dll").exists());
    let mut tx = Transaction::begin(&root, false).unwrap();
    let manifest = backend::install(&mut tx, &Value::Null, &config, &mut |_| {}).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        manifest["installedFileHashes"],
        expected["installedFileHashes"]
    );
    assert!(!bin.join("nvngx_dlssnr.dll").exists());
    assert!(host(&exe, "dxgi", &manifest["optiscaler"]).is_some());
    let mut change = config.clone();
    change["optiSettingsOnly"] = json!(true);
    change["optiSettings"] = json!({"version":"0.10.17","values":{"Passes":"2","Pass2Style":"1"}});
    let mut tx = Transaction::begin(&root, false).unwrap();
    let result = backend::install(&mut tx, &Value::Null, &change, &mut |_| {}).unwrap();
    assert_eq!(result, json!({"ok":true,"restartRequired":true}));
    tx.commit().unwrap();
    let file = bin.join("OptiScaler.ini");
    let configured = fs::read_to_string(&file).unwrap();
    assert_eq!(ini::get(&configured, "DlssNr", "Passes"), Some("2"));
    let mut tx = Transaction::begin(&root, false).unwrap();
    assert_eq!(
        backend::install(&mut tx, &Value::Null, &change, &mut |_| {}).unwrap()["restartRequired"],
        false
    );
    check_conflicts(&tx, &exe, &manifest, "dxgi", release).unwrap();
    backend::install(&mut tx, &Value::Null, &config, &mut |_| {}).unwrap();
    tx.commit().unwrap();
    assert_eq!(
        ini::get(&fs::read_to_string(&file).unwrap(), "DlssNr", "Pass2Style"),
        Some("1")
    );
    let mut tx = Transaction::begin_restore(&root, false).unwrap();
    restore::run(&mut tx, &profile, &mut |_| {}).unwrap();
    tx.commit().unwrap();
    assert!(!root.join(MANIFEST).exists());
    assert_eq!(fs::read_dir(&bin).unwrap().count(), 1);
    assert!(exe.is_file());
}
