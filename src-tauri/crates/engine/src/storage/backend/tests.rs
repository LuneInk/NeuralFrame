use super::*;
use crate::{
    library::inspection::scan_source,
    storage::{apply, restore, transaction::MANIFEST},
};
use std::fs;
use tempfile::tempdir;

#[test]
fn profiles_are_per_executable_and_api_and_reject_directory_escape() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let exe = root.join("Game.exe");
    fs::write(&exe, b"stub").unwrap();
    fs::write(
        root.join("ReShade.ini"),
        "[GENERAL]\nPresetPath=.\\Custom.ini",
    )
    .unwrap();
    fs::write(root.join("Custom.ini"), "USER=1").unwrap();
    let mut tx = Transaction::begin(root, true).unwrap();
    let mut prior = tx.begin_manifest(&exe, "dxgi", false).unwrap();
    prior["route"] = json!("native");
    save_profile(&mut tx, &prior).unwrap();
    let saved = load_profile(&tx, &exe, "dxgi", "native").unwrap();
    assert_eq!(saved["Custom.ini"], "USER=1");
    assert_eq!(
        load_profile(&tx, &exe, "d3d9", "native").unwrap(),
        json!({})
    );
    assert_eq!(
        load_profile(&tx, &root.join("Other.exe"), "dxgi", "native").unwrap(),
        json!({})
    );
    let profile = profile_path(&tx, &exe, "dxgi", "native").unwrap();
    tx.write_json(
        &profile,
        &json!({"version":1,"files":{"..\\escape.ini":"bad"}}),
    )
    .unwrap();
    assert!(load_profile(&tx, &exe, "dxgi", "native").is_err());
    assert!(!root.join(BACKUP).exists());
}

#[test]
fn vulkan_switch_and_invalid_monitor_choice_do_not_touch_game_files() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let exe = root.join("Game.exe");
    fs::write(&exe, b"stub").unwrap();
    let mut tx = Transaction::begin(root, true).unwrap();
    let mut old = tx.begin_manifest(&exe, "vulkan", true).unwrap();
    old["route"] = json!("feeder");
    tx.save_manifest(&old).unwrap();
    let config = json!({"route":"native","api":"dxgi","exePath":exe});
    let err = install(&mut tx, &Value::Null, &config, &mut |_| {}).unwrap_err();
    assert_eq!(
        crate::review::response(&err)["code"],
        "errBackendVulkanSwitch"
    );
    let config = json!({"route":"hud","api":"vulkan","exePath":exe,"monitorCorner":4});
    assert!(
        install(&mut tx, &Value::Null, &config, &mut |_| {})
            .unwrap_err()
            .to_string()
            .contains("位置")
    );
    assert_eq!(tx.active_manifest().unwrap().unwrap(), old);
    assert!(!root.join(BACKUP).exists());
}

/// Uses the same verified component view as the desktop app, never invokes
/// the binaries or modifies the component cache. Every game is a temp fixture.
#[test]
#[ignore = "requires a complete NEURALFRAME_TEST_PAYLOAD_DIR"]
fn reviewed_feeder_and_classic_round_trip_real_components() {
    let payload = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").expect("payload"));
    let source = scan_source(&payload);
    assert_eq!(source["ok"], true);
    for (bits, route) in [
        (64, "feeder"),
        (32, "feeder"),
        (64, "native"),
        (64, "renodx"),
    ] {
        let temp = tempdir().unwrap();
        let root = temp.path().join("测试游戏");
        let profile = temp.path().join("Profile");
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir(&profile).unwrap();
        let exe = bin.join("Game.exe");
        fs::write(&exe, b"stub").unwrap();
        let original = b"[GENERAL]\r\nPresetPath=.\\Custom.ini\r\n[USER]\r\nValue=original\r\n";
        fs::write(bin.join("ReShade.ini"), original).unwrap();
        fs::write(bin.join("Custom.ini"), b"Preset=1").unwrap();
        let scan = json!({"chosen":{"path":exe,"api":"dxgi","apiLabel":"DirectX 11","bitness":bits},"dlssFiles":[]});
        let config = json!({"route":route,"gameDir":root,"exePath":exe,"api":"dxgi","apiLabel":"DirectX 11","bitness":bits,
            "reshadeSetup":apply::reshade_setup(&payload),"payloadDir":payload,"userDataDir":profile,
            "installReShade":true,"addMissingDlss":true,"source":source,"reshadeProxy":"dxgi"});
        let mut preview = Transaction::begin(&root, true).unwrap();
        let staged = install(&mut preview, &scan, &config, &mut |_| {})
            .unwrap_or_else(|e| panic!("preview {bits}/{route}: {e:?}"));
        assert!(!root.join(BACKUP).exists());
        assert_eq!(fs::read(bin.join("ReShade.ini")).unwrap(), original);
        let mut tx = Transaction::begin(&root, false).unwrap();
        let live = install(&mut tx, &scan, &config, &mut |_| {})
            .unwrap_or_else(|e| panic!("install {bits}/{route}: {e:?}"));
        for field in [
            "added",
            "replaced",
            "addedDirs",
            "route",
            "installedFileHashes",
            "neuralConsumers",
        ] {
            assert_eq!(staged[field], live[field], "{bits}/{route}/{field}");
        }
        tx.commit().unwrap();
        let host = if bits == 32 {
            bin.join("host64")
        } else {
            bin.clone()
        };
        assert!(host.join("nvngx_dlssnr.dll").is_file(), "{bits}/{route}");
        assert!(host.join("dxgi.dll").is_file());
        if route == "feeder" {
            assert_eq!(live["feeder"]["provider"], 2);
            assert!(bin.join(format!("dlss5-feed.addon{bits}")).is_file());
            assert_eq!(
                bin.join("host64/dlss5-feed-host64.exe").is_file(),
                bits == 32
            );
        }
        let mut preview = Transaction::begin_restore(&root, true).unwrap();
        restore::run(&mut preview, &profile, &mut |_| {})
            .unwrap_or_else(|e| panic!("preview restore {bits}/{route}: {e:?}"));
        assert!(root.join(MANIFEST).exists());
        let mut tx = Transaction::begin_restore(&root, false).unwrap();
        restore::run(&mut tx, &profile, &mut |_| {})
            .unwrap_or_else(|e| panic!("restore {bits}/{route}: {e:?}"));
        tx.commit().unwrap();
        assert!(!root.join(MANIFEST).exists());
        assert_eq!(fs::read(bin.join("ReShade.ini")).unwrap(), original);
        assert_eq!(fs::read(bin.join("Custom.ini")).unwrap(), b"Preset=1");
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 3, "{bits}/{route}");
    }
}

#[test]
#[ignore = "requires a complete NEURALFRAME_TEST_PAYLOAD_DIR"]
fn route_switch_preserves_profiles_and_rolls_back_failed_replacement() {
    let payload = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").unwrap());
    let source = scan_source(&payload);
    let temp = tempdir().unwrap();
    let root = temp.path().join("切换路线");
    let profile = temp.path().join("Profile");
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir(&profile).unwrap();
    let exe = bin.join("Game.exe");
    fs::write(&exe, b"stub").unwrap();
    let original = b"[GENERAL]\r\nPresetPath=.\\Custom.ini\r\n[USER]\r\nValue=original\r\n";
    let ini = bin.join("ReShade.ini");
    fs::write(&ini, original).unwrap();
    fs::write(bin.join("Custom.ini"), b"Preset=1").unwrap();
    let sr = bin.join("nvngx_dlss.dll");
    let nr = bin.join("nvngx_dlssnr.dll");
    let sr_name = json!({"name":"nvngx_dlss.dll","path":sr,"bitness":64});
    let nr_name = json!({"name":"nvngx_dlssnr.dll","path":nr,"bitness":64});
    let mut cfg = json!({"route":"feeder","gameDir":root,"exePath":exe,"api":"dxgi","apiLabel":"DirectX 11","bitness":64,
        "reshadeSetup":apply::reshade_setup(&payload),"payloadDir":payload,"userDataDir":profile,
        "installReShade":true,"addMissingDlss":true,"source":source,"reshadeProxy":"dxgi"});
    let mut scan = json!({"chosen":{"path":exe,"api":"dxgi","apiLabel":"DirectX 11","bitness":64},"dlssFiles":[]});
    let mut tx = Transaction::begin(&root, false).unwrap();
    install(&mut tx, &scan, &cfg, &mut |_| {}).unwrap();
    tx.commit().unwrap();
    assert!(sr.exists() && nr.exists());
    let saved = format!(
        "{}\r\n[PERSONAL]\r\nPreferred=42\r\n",
        fs::read_to_string(&ini).unwrap()
    );
    fs::write(&ini, &saved).unwrap();
    let first = fs::read(root.join(MANIFEST)).unwrap();
    scan["dlssFiles"] = json!([sr_name, nr_name]);
    cfg["route"] = json!("native");
    // An invalid incoming payload fails after the old files have been
    // released. Rolling back must put back even the edited Feeder settings.
    let mut broken = cfg.clone();
    broken["source"]["hasNeuralRendering"] = json!(false);
    let mut tx = Transaction::begin(&root, false).unwrap();
    assert!(install(&mut tx, &scan, &broken, &mut |_| {}).is_err());
    assert!(tx.started());
    tx.rollback().unwrap();
    assert_eq!(fs::read(root.join(MANIFEST)).unwrap(), first);
    assert_eq!(fs::read_to_string(&ini).unwrap(), saved);
    assert!(bin.join("dlss5-feed.addon64").exists());
    for (route, proxy) in [("native", "dxgi"), ("native", "d3d11"), ("feeder", "dxgi")] {
        cfg["route"] = json!(route);
        cfg["reshadeProxy"] = json!(proxy);
        let mut preview = Transaction::begin(&root, true).unwrap();
        let plan = install(&mut preview, &scan, &cfg, &mut |_| {})
            .unwrap_or_else(|e| panic!("preview {route}/{proxy}: {e:?}"));
        assert!(preview.is_file(&sr) && preview.is_file(&nr));
        let mut tx = Transaction::begin(&root, false).unwrap();
        let deployed = install(&mut tx, &scan, &cfg, &mut |_| {})
            .unwrap_or_else(|e| panic!("install {route}/{proxy}: {e:?}"));
        tx.commit().unwrap();
        for field in [
            "route",
            "added",
            "addedDirs",
            "replaced",
            "installedFileHashes",
        ] {
            assert_eq!(plan[field], deployed[field], "{route}/{proxy}/{field}");
        }
        assert!(sr.exists() && nr.exists());
        assert_eq!(bin.join("dlss5-feed.addon64").exists(), route == "feeder");
        assert_eq!(bin.join("dxgi.dll").exists(), proxy == "dxgi");
        assert_eq!(bin.join("d3d11.dll").exists(), proxy == "d3d11");
        assert_eq!(
            fs::read_to_string(&ini).unwrap().contains("Preferred=42"),
            route == "feeder"
        );
    }
    let mut tx = Transaction::begin_restore(&root, false).unwrap();
    restore::run(&mut tx, &profile, &mut |_| {}).unwrap();
    tx.commit().unwrap();
    assert_eq!(fs::read(&ini).unwrap(), original);
    assert_eq!(fs::read_dir(&bin).unwrap().count(), 3);
}

#[test]
#[ignore = "requires NEURALFRAME_TEST_PAYLOAD_DIR including the pinned dgVoodoo and Lumenite archives"]
fn legacy_wrappers_preloader_and_motion_provider_round_trip_offline() {
    use crate::{download::Transfer, runtime};
    let payload = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").unwrap());
    let source = scan_source(&payload);
    let temp = tempdir().unwrap();
    let profile = temp.path().join("Profile");
    let library = components::Library::new(&profile, temp.path());
    let cache = profile.join("components");
    fs::create_dir_all(&cache).unwrap();
    let archives = payload.join("enhanced/components");
    for (dependency, archive, pin) in [
        (
            "dgvoodoo",
            format!("dgVoodoo2-{}.zip", text(&apply::DGVOODOO["version"])),
            &*apply::DGVOODOO,
        ),
        (
            "lumenite",
            format!("LumeniteFX-{}.zip", &text(&apply::LUMENITE["commit"])[..8]),
            &*apply::LUMENITE,
        ),
    ] {
        let copy = cache.join(&archive);
        fs::copy(archives.join(archive), &copy).unwrap();
        assert!(runtime::valid(&copy, pin));
        runtime::prepare_addon(
            &library,
            dependency,
            &Transfer::default(),
            &json!({}),
            |_| {},
        )
        .unwrap();
    }
    for (api, bits, hook) in [
        ("ddraw", 32, "DDraw.dll"),
        ("d3d8", 32, "D3D8.dll"),
        ("opengl", 32, "opengl32.dll"),
        ("d3d9", 64, "D3D9.dll"),
    ] {
        let game = temp.path().join(api);
        let bin = game.join("bin");
        let exe = bin.join("Legacy.exe");
        fs::create_dir_all(bin.join("renderers")).unwrap();
        fs::write(&exe, b"stub").unwrap();
        let user_config = bin.join("renderers/dgVoodoo.conf");
        fs::write(&user_config, b"[User]\r\nMemo=original\r\n").unwrap();
        let reserved = api == "d3d8";
        if reserved {
            fs::write(bin.join("winmm.dll"), b"external sound plugin").unwrap();
        }
        let scan = json!({"chosen":{"path":exe,"api":api,"bitness":bits},"dlssFiles":[]});
        let mut cfg = json!({"route":"feeder","gameDir":game,"exePath":exe,"api":api,"apiLabel":api,"bitness":bits,
            "payloadDir":payload,"userDataDir":profile,"source":source,"runtimeStack":"oct2026-310.9.16",
            "installReShade":true,"addMissingDlss":true,"reshadeProxy":"dxgi"});
        let mut preview = Transaction::begin(&game, true).unwrap();
        let mut assets = source.clone();
        apply::prepare_feeder(&mut preview, &cfg, &mut assets, &mut |_| {}).unwrap();
        cfg["source"] = assets;
        let staged = install(&mut preview, &scan, &cfg, &mut |_| {})
            .unwrap_or_else(|e| panic!("preview {api}: {e:?}"));
        assert_eq!(staged["feeder"]["provider"], if bits == 32 { 2 } else { 3 });
        assert!(!game.join(BACKUP).exists() && !bin.join(hook).exists());
        assert!(preview.external_steps.is_empty());
        let mut tx = Transaction::begin(&game, false).unwrap();
        let mut assets = source.clone();
        tx.reviewed_fallbacks = Some(preview.optional_dependencies.clone());
        apply::prepare_feeder(&mut tx, &cfg, &mut assets, &mut |_| {}).unwrap();
        cfg["source"] = assets;
        let receipt = install(&mut tx, &scan, &cfg, &mut |_| {})
            .unwrap_or_else(|e| panic!("install {api}: {e:?}"));
        assert!(receipt["legacyRegistry"].is_null());
        assert_eq!(
            receipt["installedFileHashes"],
            staged["installedFileHashes"]
        );
        tx.commit().unwrap();
        assert!(bin.join(hook).is_file());
        assert_eq!(bin.join("D3DImm.dll").exists(), api == "ddraw");
        if bits == 32 {
            if reserved {
                assert_eq!(
                    fs::read(bin.join("winmm.dll")).unwrap(),
                    b"external sound plugin"
                );
            } else {
                assert!(bin.join("winmm.dll").is_file());
            }
            assert_eq!(bin.join("NeuralFrame-Legacy.ini").is_file(), !reserved);
        }
        if api == "opengl" {
            assert!(bin.join("ReShade32.dll").is_file());
        }
        let mut tx = Transaction::begin_restore(&game, false).unwrap();
        restore::run(&mut tx, &profile, &mut |_| {}).unwrap();
        tx.commit().unwrap();
        assert_eq!(
            fs::read(&user_config).unwrap(),
            b"[User]\r\nMemo=original\r\n"
        );
        if reserved {
            assert_eq!(
                fs::read(bin.join("winmm.dll")).unwrap(),
                b"external sound plugin"
            );
        }
        assert_eq!(
            fs::read_dir(&bin).unwrap().count(),
            if reserved { 3 } else { 2 },
            "{api}"
        );
    }
}
