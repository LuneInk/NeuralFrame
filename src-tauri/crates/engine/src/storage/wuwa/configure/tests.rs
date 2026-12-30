use super::*;
use crate::{
    components::Library,
    review::{Hooks, Review, Sessions},
    runtime,
    storage::{
        combined, restore,
        transaction::{BACKUP, MANIFEST},
    },
};
use std::sync::atomic::AtomicBool;

struct Fixture {
    temp: tempfile::TempDir,
    game: PathBuf,
    root: PathBuf,
    bin: PathBuf,
    profile: PathBuf,
    scan: Value,
    config: Value,
}
impl Hooks for Fixture {
    fn checks(&self, _: &Path, _: &Value) -> Result<Vec<Value>> {
        Ok(vec![])
    }
    fn consent(&self, _: &Path, _: &Value) -> Result<bool> {
        Ok(true)
    }
    fn grace_period(&self) {}
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().join("Game");
        let root = game.join("Wuthering Waves Game");
        let exe = root.join(CLIENT);
        let bin = exe.parent().unwrap().to_owned();
        let profile = temp.path().join("Profile");
        let payload = runtime::view_path(&profile);
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&profile).unwrap();
        crate::storage::tests::write_game(&exe, 64, b"D3D12CreateDevice");
        fs::write(root.join("Wuthering Waves.exe"), b"launcher").unwrap();
        let scan = crate::library::inspection::scan_game(&game, Some(&exe));
        assert_eq!(
            key(Path::new(text(&scan["chosen"]["path"]))),
            key(&exe),
            "{scan}"
        );
        assert_eq!(scan["chosen"]["api"], "dxgi");
        let config = json!({"payloadDir":payload,"userDataDir":profile,"resources":temp.path(),"hardwareProfile":"rtx40_laptop",
            "gpuName":"NVIDIA GeForce RTX 4070 Laptop GPU","nvidiaPresent":true,"detectedHardware":{"gpu":{"name":"NVIDIA GeForce RTX 4070 Laptop GPU","driver":"617.42","nvidiaPresent":true}}});
        Self {
            temp,
            game,
            root,
            bin,
            profile,
            scan,
            config,
        }
    }
    fn cache(&self, neural: bool) {
        let src = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").unwrap());
        let out = runtime::view_path(&self.profile);
        for name in [
            "enhanced/mfg/MFGUnlocker.dll",
            "enhanced/mfg/licenses/MFG-Unlocker-LICENSE.txt",
            "streamline/nvngx_dlssnr.dll",
        ] {
            if !neural && name.starts_with("streamline") {
                continue;
            }
            let path = out.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::copy(src.join(name), path).unwrap();
        }
    }
    fn package(&self, version: &str) -> Value {
        let reference = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_REFERENCE_DIR").unwrap());
        let archive = reference.join(format!("MFGUnlocker-v{version}.zip"));
        let stop = AtomicBool::new(false);
        let extracted = self.temp.path().join(version);
        crate::archive::unpack(&archive, &extracted, &stop).unwrap();
        Library::new(&self.profile,self.temp.path()).import_package(&json!({"component":"mfg-universal","version":version,"files":{"MFGUnlocker.dll":extracted.join("MFGUnlocker.dll")},"source":"test fixture"}),&stop).unwrap()["id"].clone()
    }
    fn configure(&self, extra: &Value, preview: bool) -> Result<Value> {
        let mut options = self.config.clone();
        options
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let mut tx = Transaction::begin(&self.game, preview)?;
        let ret = configure(&mut tx, &self.root, &self.scan, &options, &mut |_| {})?;
        if !preview {
            tx.commit()?;
        }
        Ok(ret)
    }
    fn reviewed(&self, options: &Value) -> Result<Value> {
        let mut config = self.config.clone();
        config
            .as_object_mut()
            .unwrap()
            .extend(options.as_object().unwrap().clone());
        let request = json!({"kind":"enhanced","config":config});
        let review = Review::new(&self.profile);
        let sessions = Sessions::default();
        let run = |token: &Value| {
            review.run(&sessions, &self.game, &request, token, self, |_, tx| {
                combined::apply(tx, &self.scan, &config, &mut |_| {})
            })
        };
        let before = self.manifest();
        let preview = run(&Value::Null)?;
        assert_eq!(before, self.manifest());
        assert!(preview["preview"]["token"].is_string(), "{preview}");
        let confirmed = run(&preview["preview"]["token"])?;
        assert_eq!(confirmed["ok"], true, "{confirmed}");
        Ok(confirmed)
    }
    fn manifest(&self) -> Value {
        Transaction::begin_restore(&self.game, true)
            .unwrap()
            .active_manifest()
            .unwrap()
            .unwrap_or_default()
    }
    fn restore(&self) {
        let review = Review::new(&self.profile);
        let sessions = Sessions::default();
        let run = |token: &Value| {
            review.run(
                &sessions,
                &self.game,
                &json!({"kind":"restore"}),
                token,
                self,
                |_, tx| restore::run(tx, &self.profile, &mut |_| {}),
            )
        };
        let preview = run(&Value::Null).unwrap();
        assert!(self.game.join(MANIFEST).is_file());
        let confirmed = run(&preview["preview"]["token"]).unwrap();
        assert_eq!(confirmed["ok"], true, "{confirmed}");
        assert!(!self.game.join(MANIFEST).exists());
    }
}

#[test]
fn rejects_bad_parameters_foreign_files_and_launcher_ownership_before_writes() {
    let f = Fixture::new();
    for bad in [
        json!({"mfgMode":"x7"}),
        json!({"resetNeuralTuning":1}),
        json!({"mfgPackageId":"A".repeat(64)}),
        json!({"mfgAdvanced":{"diagnosticLogging":0}}),
        json!({"mfgAdvanced":{"model":1.1}}),
        json!({"mfgAdvanced":{"tone":-0.1}}),
        json!({"mfgMode":"x3","nvidiaPresent":false}),
    ] {
        assert!(f.configure(&bad, false).is_err(), "{bad}");
    }
    let request = json!({"mfgMode":"x2"});
    fs::write(f.bin.join(PROXY), b"plugin").unwrap();
    assert!(
        f.configure(&request, false)
            .unwrap_err()
            .to_string()
            .contains("其他插件")
    );
    fs::write(f.root.join(INDEX),serde_json::to_vec(&json!({"resource":[{"dest":"Client/Binaries/Win64/version.dll","size":6,"md5":"0".repeat(32)}]})).unwrap()).unwrap();
    assert!(
        f.configure(&request, false)
            .unwrap_err()
            .to_string()
            .contains("官方资源")
    );
    fs::write(f.root.join(INDEX), b"{}").unwrap();
    assert!(
        f.configure(&request, false)
            .unwrap_err()
            .to_string()
            .contains("格式无效")
    );
    assert_eq!(fs::read(f.bin.join(PROXY)).unwrap(), b"plugin");
    assert!(!f.game.join(BACKUP).exists());
}

#[test]
fn off_preference_needs_no_runtime_and_manual_tuning_survives() {
    let f = Fixture::new();
    let request = json!({"neuralMode":"off","neuralModelId":"310.9.16-oct2026"});
    f.configure(&request, true).unwrap();
    assert!(!f.game.join(BACKUP).exists());
    f.configure(&request, false).unwrap();
    assert_eq!(
        f.manifest()["neuralRendering"]["rememberedModelId"],
        "310.8.SF-v2"
    );
    assert!(!f.bin.join(CONTROL).exists());
    let mut settings =
        json!({"dlss5PassCount":9,"dynamicTargetFrameRate":120,"dynamicExperimental56":true});
    let mut record = json!({"neuralRendering":{"hardwareProfile":"rtx40_laptop"}});
    let mut opts = json!({"hardwareProfile":"rtx40_laptop","neuralMode":"legacy","mfgMode":"dynamic","mfgAdvanced":{"tone":0.25}});
    let model = json!({"id":"310.8.0-RTX40","sha256":"b".repeat(64)});
    profile::save(&opts, &mut record, &mut settings, &model, false);
    assert_eq!(settings["dlss5PassCount"], 9);
    assert_eq!(settings["dynamicTargetFrameRate"], 120);
    assert_eq!(settings["dynamicExperimental56"], true);
    assert_eq!(settings["dlss5ToneIntensity"], 0.25);
    opts["resetNeuralTuning"] = json!(true);
    profile::save(&opts, &mut record, &mut settings, &model, false);
    assert_eq!(
        settings["dlss5PassCount"],
        neural_settings("rtx40_laptop")["dlss5PassCount"]
    );
}

#[test]
fn stale_receipt_cannot_authorize_a_new_configuration() {
    let f = Fixture::new();
    let mut tx = Transaction::begin(&f.game, true).unwrap();
    let initial = Snapshot::capture(&tx, &f.root, &Value::Null).unwrap();
    let mut manifest = tx
        .begin_manifest(&f.root.join(CLIENT), "dxgi", false)
        .unwrap();
    tx.save_manifest(&manifest).unwrap();
    assert!(Snapshot::capture(&tx, &f.root, &Value::Null).is_err());
    let config = json!({"neuralMode":"off","neuralModelId":"different-model"});
    assert!(save_off(&mut tx, &initial, &mut manifest, &config).is_err());
    assert!(tx.active_manifest().unwrap().unwrap()["neuralRendering"].is_null());
    assert!(!f.game.join(BACKUP).exists());
}

#[test]
fn detects_changes_during_preparation_and_refuses_unowned_config() {
    let f = Fixture::new();
    let tx = Transaction::begin(&f.game, true).unwrap();
    let initial = Snapshot::capture(&tx, &f.root, &Value::Null).unwrap();
    fs::write(f.bin.join(CONTROL), b"{}").unwrap();
    assert!(initial.validate(&tx).is_err());
    assert!(
        f.configure(&json!({"mfgMode":"x3"}), false)
            .unwrap_err()
            .to_string()
            .contains("来源未确认")
    );
    assert_eq!(fs::read(f.bin.join(CONTROL)).unwrap(), b"{}");
    assert!(!f.game.join(BACKUP).exists());
}

#[test]
#[ignore = "requires NEURALFRAME_TEST_PAYLOAD_DIR and NEURALFRAME_TEST_REFERENCE_DIR"]
fn reviewed_package_upgrade_downgrade_and_restore() {
    let f = Fixture::new();
    f.cache(false);
    let id = f.package("1.7.2");
    let latest = f.package("1.8.1");
    let advanced = json!({"model":1,"structure":1.25,"tone":0.75,"characterMask":true,"character":0.5,"diagnosticLogging":true});
    let installed = f
        .reviewed(&json!({"mfgMode":"x3","mfgPackageId":id,"mfgAdvanced":advanced}))
        .unwrap();
    assert_eq!(installed["ok"], true);
    let status = inspect_proxy(&f.bin, &f.manifest(), Some(&f.profile));
    assert_eq!(status["mfg"]["packageId"], id);
    assert_eq!(status["mfg"]["advanced"], advanced);
    assert_eq!(status["mfg"]["mode"], "x3");
    assert!(
        fs::read_to_string(f.bin.join(LICENSE))
            .unwrap()
            .contains("MIT")
    );
    f.reviewed(&json!({"mfgMode":"x4"})).unwrap();
    assert_eq!(f.manifest()["mfgLoader"]["packageId"], id);
    f.reviewed(&json!({"mfgMode":"dynamic","mfgPackageId":latest}))
        .unwrap();
    assert!(!f.bin.join(CONTROL).exists() && !f.bin.join(UI).exists());
    assert!(f.bin.join(MOD_CONTROL).exists() && f.bin.join(MOD_UI).exists());
    assert_eq!(f.manifest()["mfgLoader"]["packageId"], latest);
    fs::write(f.bin.join(CONTROL), b"{}").unwrap();
    assert!(
        f.configure(&json!({"mfgMode":"x3"}), true)
            .unwrap_err()
            .to_string()
            .contains("同时检测到")
    );
    fs::remove_file(f.bin.join(CONTROL)).unwrap();
    f.reviewed(&json!({"mfgMode":"x3","mfgPackageId":""}))
        .unwrap();
    assert!(f.bin.join(CONTROL).exists() && f.bin.join(UI).exists());
    assert!(!f.bin.join(MOD_CONTROL).exists() && !f.bin.join(MOD_UI).exists());
    f.restore();
    for name in [PROXY, CONTROL, MOD_CONTROL, LICENSE, UI, MOD_UI] {
        assert!(!f.bin.join(name).exists(), "{name}");
    }
}

#[test]
#[ignore = "requires NEURALFRAME_TEST_PAYLOAD_DIR"]
fn reviewed_disable_releases_only_owned_binaries() {
    let f = Fixture::new();
    f.cache(true);
    let stock = f.root.join("nvngx_dlssg.dll");
    fs::write(&stock, b"abc").unwrap();
    fs::write(f.root.join(INDEX),serde_json::to_vec(&json!({"resource":[{"dest":"nvngx_dlssg.dll","size":3,"md5":"900150983cd24fb0d6963f7d28e17f72"}]})).unwrap()).unwrap();
    f.reviewed(&json!({"mfgMode":"x2","neuralMode":"latest_compatible"}))
        .unwrap();
    assert!(f.bin.join(PROXY).exists() && f.bin.join(MODEL).exists());
    f.reviewed(&json!({"mfgMode":"off"})).unwrap();
    assert!(f.bin.join(PROXY).exists() && f.bin.join(MODEL).exists());
    f.reviewed(&json!({"neuralMode":"off"})).unwrap();
    assert!(!f.bin.join(PROXY).exists() && !f.bin.join(MODEL).exists());
    assert!(f.bin.join(CONTROL).exists());
    assert_eq!(fs::read(&stock).unwrap(), b"abc");
    f.restore();
    assert_eq!(fs::read(&stock).unwrap(), b"abc");
    assert!(!f.bin.join(CONTROL).exists());
}

#[test]
#[ignore = "requires NEURALFRAME_TEST_PAYLOAD_DIR and NEURALFRAME_TEST_REFERENCE_DIR"]
fn external_loader_and_ownership_record_require_verified_originals_and_restore_together() {
    let f = Fixture::new();
    f.cache(false);
    let id = f.package("1.7.3");
    let proxy = f.bin.join(PROXY);
    let record = f.bin.join(ENGINE_RECEIPT);
    let control = f.bin.join(CONTROL);
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::copy(
        runtime::view_path(&f.profile).join("enhanced/mfg/MFGUnlocker.dll"),
        &proxy,
    )
    .unwrap();
    let original = sha256(&proxy).unwrap();
    let receipt = format!(
        "{{\r\n    \"backend\":\"rtx40mfg\", \"proxy\":\"version.dll\", \"hashes\":{{\"version.dll\":\"{original}\"}}, \"other\":13\r\n}}"
    );
    fs::write(&record, &receipt).unwrap();
    fs::write(&control, br#"{"followGame":true,"custom":"player"}"#).unwrap();
    let request = json!({"mfgMode":"x3","mfgPackageId":id});
    assert!(f.configure(&request, false).is_err());
    assert!(!f.game.join(BACKUP).exists());
    let mut tx = Transaction::begin(&f.game, false).unwrap();
    let mut m = tx
        .begin_manifest(&f.root.join(CLIENT), "dxgi", true)
        .unwrap();
    let receipt_hash = sha256(&record).unwrap();
    m["route"] = json!("wuwa-proxy");
    m["mfgLoader"] = json!({"version":"1.7.2","sha256":original,"packageId":null});
    m["rtxControlHash"] = json!(sha256(&control).unwrap());
    m["rtxProxySwap"] = json!({"proxyBefore":original,"proxyAfter":original,"receiptBefore":receipt_hash,"receiptAfter":receipt_hash});
    for (source, kind) in [(&proxy, "proxy"), (&control, "config"), (&record, "config")] {
        tx.track_before_write(&mut m, source, &json!({"kind":kind}), None)
            .unwrap();
    }
    tx.save_manifest(&m).unwrap();
    tx.commit().unwrap();
    let backup = original_path(&f.game, &m, &tx.relative(&record).unwrap()).unwrap();
    fs::write(&backup, b"damaged backup").unwrap();
    assert!(f.configure(&request, true).is_err());
    assert_eq!(sha256(&proxy).unwrap(), original);
    assert_eq!(fs::read_to_string(&record).unwrap(), receipt);
    fs::write(&backup, &receipt).unwrap();
    f.reviewed(&request).unwrap();
    let upgraded = sha256(&proxy).unwrap();
    assert_ne!(upgraded, original);
    let linked: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    assert_eq!(linked["hashes"][PROXY], upgraded);
    assert_eq!(linked["other"], 13);
    assert_eq!(read_control(&control).unwrap()["custom"], "player");
    f.reviewed(&json!({"mfgMode":"x4"})).unwrap();
    fs::write(f.root.join(CLIENT), b"incomplete game update").unwrap();
    f.restore();
    assert_eq!(sha256(&proxy).unwrap(), original);
    assert_eq!(fs::read_to_string(&record).unwrap(), receipt);
    assert_eq!(
        fs::read(&control).unwrap(),
        br#"{"followGame":true,"custom":"player"}"#
    );
}

#[test]
#[ignore = "requires NEURALFRAME_TEST_PAYLOAD_DIR and NEURALFRAME_TEST_REFERENCE_DIR"]
fn moved_utf16_ui_and_control_return_to_the_original_location_with_new_player_edits() {
    let f = Fixture::new();
    f.cache(false);
    let id = f.package("1.8.1");
    fs::write(
        f.root.join(INDEX),
        serde_json::to_vec(
            &json!({"resource":[{"dest":"Wuthering Waves.exe","size":8,"md5":"0".repeat(32)}]}),
        )
        .unwrap(),
    )
    .unwrap();
    let first =
        crate::storage::optiscaler::shared::encode(&[255, 254], "[PLAYER]\r\nMemo=游戏原始\r\n");
    fs::write(f.bin.join(UI), &first).unwrap();
    fs::write(
        f.bin.join(CONTROL),
        br#"{"followGame":true,"custom":"original"}"#,
    )
    .unwrap();
    f.reviewed(&json!({"mfgMode":"x3","mfgPackageId":id,"mfgAdvanced":{"diagnosticLogging":true}}))
        .unwrap();
    let ui = fs::read(f.bin.join(MOD_UI)).unwrap();
    assert!(ui.starts_with(&[255, 254]));
    assert_eq!(
        ini::get(&ini::decode(&ui), "PLAYER", "Memo"),
        Some("游戏原始")
    );
    assert!(!f.bin.join(UI).exists() && !f.bin.join(CONTROL).exists());
    let updated = crate::storage::optiscaler::shared::encode(&ui, "[PLAYER]\r\nMemo=玩家更新\r\n");
    let control = br#"{"followGame":true,"custom":"player"}"#;
    fs::write(f.bin.join(MOD_UI), &updated).unwrap();
    fs::write(f.bin.join(MOD_CONTROL), control).unwrap();
    f.restore();
    assert!(!f.bin.join(MOD_CONTROL).exists() && !f.bin.join(MOD_UI).exists());
    assert_eq!(fs::read(f.bin.join(UI)).unwrap(), updated);
    assert_eq!(fs::read(f.bin.join(CONTROL)).unwrap(), control);
}
