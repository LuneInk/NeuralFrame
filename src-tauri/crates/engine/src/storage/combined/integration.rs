//! Run both classic modules through the normal preview and confirmation
//! path with the pinned archives, without loading a DLL or launching a game.
use super::*;
use crate::{
    components::Library,
    review::{Hooks, Review, Sessions},
    runtime,
    storage::{
        restore, sha256,
        tests::write_game,
        transaction::{MANIFEST, PENDING},
    },
};
use std::{fs, path::PathBuf};

struct Offline;
impl Hooks for Offline {
    fn checks(&self, _: &Path, _: &Value) -> Result<Vec<Value>> {
        Ok(vec![])
    }
    fn consent(&self, _: &Path, _: &Value) -> Result<bool> {
        Ok(true)
    }
    fn grace_period(&self) {}
}

fn populate(source: &Path, profile: &Path, request: &Value) -> Result<()> {
    let library = Library::new(profile, profile);
    let cache = runtime::Cache::new(&library);
    for id in cache.required(request)? {
        for file in rows(&cache.get(&id)?["files"]) {
            let name = text(&file["path"]);
            let dest = library.payload.join(name);
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::copy(source.join(name), &dest)?;
        }
    }
    cache.require(request)
}

fn reviewed(game: &Path, profile: &Path, exe: &Path, config: &Value) -> Result<Value> {
    let review = Review::new(profile);
    let sessions = Sessions::default();
    let undo = config.is_null();
    let request = if undo {
        json!({"kind":"restore"})
    } else {
        json!({"kind":"enhanced","config":config})
    };
    let action = |token: &Value| {
        review.run(&sessions, game, &request, token, &Offline, |_, tx| {
            if undo {
                restore::run(tx, profile, &mut |_| {})
            } else {
                let current = scan_game(game, Some(exe));
                apply(tx, &current, config, &mut |_| {})
            }
        })
    };
    let before = fs::read(game.join(MANIFEST)).ok();
    let preview = action(&Value::Null)?;
    assert_eq!(fs::read(game.join(MANIFEST)).ok(), before);
    assert!(preview["preview"]["token"].is_string(), "{preview}");
    let confirmed = action(&preview["preview"]["token"])?;
    assert_eq!(confirmed["ok"], true, "{confirmed}");
    Ok(confirmed)
}

#[test]
#[ignore = "requires a complete NEURALFRAME_TEST_PAYLOAD_DIR"]
fn neural_and_mfg_rollback_upgrade_disable_and_restore() -> Result<()> {
    let source = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").unwrap());
    let tmp = tempfile::tempdir()?;
    let game = tmp.path().join("游戏");
    let profile = tmp.path().join("profile");
    let payload = runtime::view_path(&profile);
    let exe = game.join("Game.exe");
    fs::create_dir(&game)?;
    fs::create_dir(&profile)?;
    write_game(&exe, 64, b"D3D12CreateDevice");
    let original = b"[GENERAL]\r\nPresetPath=.\\Custom.ini\r\n[USER]\r\nKeep=1\r\n";
    fs::write(game.join("ReShade.ini"), original)?;
    fs::write(game.join("Custom.ini"), b"User=1")?;
    let stock = source.join("streamline");
    let sr = "nvngx_dlss.dll";
    let fg = "nvngx_dlssg.dll";
    let nr = "nvngx_dlssnr.dll";
    let mfg = "renodx-mfgunlock.addon64";
    for name in [sr, fg] {
        fs::copy(stock.join(name), game.join(name))?;
    }
    let original_files = || -> Result<()> {
        for name in [sr, fg] {
            assert_eq!(
                sha256(&game.join(name))?,
                sha256(&stock.join(name))?,
                "{name}"
            );
        }
        for name in [
            PENDING,
            MANIFEST,
            nr,
            mfg,
            "renodx-dlss5.addon64",
            "dxgi.dll",
        ] {
            assert!(!game.join(name).exists(), "{name}");
        }
        assert_eq!(fs::read(game.join("ReShade.ini"))?, original);
        assert_eq!(fs::read(game.join("Custom.ini"))?, b"User=1");
        Ok(())
    };
    let scan = scan_game(&game, Some(&exe));
    assert_eq!(scan["chosen"]["hasNativeDlss"], true, "{scan}");
    assert_eq!(scan["chosen"]["hasNativeDlssFg"], true, "{scan}");
    let config = json!({"gameDir":game,"exePath":exe,"payloadDir":payload,"userDataDir":profile,"resources":tmp.path(),
        "detectedHardware":{"gpu":{"name":"NVIDIA GeForce RTX 4070 Laptop GPU","driver":"617.42","nvidiaPresent":true}},
        "hardwareProfile":"rtx40_laptop","neuralMode":"latest_compatible","mfgMode":"x3","runtimeStack":"oct2026-310.9.16"});
    let request = json!({"kind":"enhanced","config":config,"route":"native","mfgRoute":"native","target":scan["chosen"],"scan":scan});
    let mut empty = Transaction::begin(&game, true)?;
    let missing = apply(&mut empty, &scan, &config, &mut |_| {}).unwrap_err();
    assert!(missing.is::<runtime::Missing>(), "{missing:?}");
    assert!(empty.changes()?.is_empty());
    populate(&source, &profile, &request)?;
    // A selected native-only FG build fails in the second stage. The first
    // stage really wrote the model, so rollback must recover both layers.
    let mut interrupted = Transaction::begin(&game, false)?;
    interrupted.native_only_fg = true;
    let err = apply(&mut interrupted, &scan, &config, &mut |_| {}).unwrap_err();
    assert!(err.to_string().contains("原生帧生成"), "{err:?}");
    assert!(game.join(nr).exists());
    interrupted.rollback()?;
    original_files()?;

    let run = |config: &Value| reviewed(&game, &profile, &exe, config);
    let result = run(&config)?;
    assert_eq!(result["neuralResult"]["mode"], "latest_compatible");
    assert_eq!(result["mfgResult"]["mode"], "x3");
    assert!(game.join(mfg).is_file() && game.join(nr).is_file());
    let record = Transaction::begin(&game, true)?.active_manifest()?.unwrap();
    assert_eq!(record["route"], "native");
    assert_eq!(record["mfg"]["runtimeStack"], config["runtimeStack"]);
    assert_eq!(
        record["neuralRendering"]["runtimeStack"],
        config["runtimeStack"]
    );
    let modern = source.join("enhanced/streamline-2.14.16");
    for name in [sr, fg] {
        assert_eq!(
            sha256(&game.join(name))?,
            sha256(&modern.join(name))?,
            "{name}"
        );
    }

    let mut disable = config.clone();
    disable.as_object_mut().unwrap().remove("neuralMode");
    disable["mfgMode"] = json!("off");
    let status = run(&disable)?;
    assert_eq!(status["mfgResult"]["mode"], "off");
    assert!(!game.join(mfg).exists());
    assert!(game.join(nr).exists());
    assert_eq!(sha256(&game.join(fg))?, sha256(&stock.join(fg))?);
    run(&Value::Null)?;
    original_files()
}

#[test]
#[ignore = "requires a complete NEURALFRAME_TEST_PAYLOAD_DIR"]
fn feeder_uses_an_isolated_host_for_32_bit_games_and_skips_mfg() -> Result<()> {
    let source = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").unwrap());
    let tmp = tempfile::tempdir()?;
    let game = tmp.path().join("Legacy");
    let profile = tmp.path().join("profile");
    let exe = game.join("Game.exe");
    fs::create_dir(&game)?;
    fs::create_dir(&profile)?;
    write_game(&exe, 32, b"D3D11CreateDevice");
    let scan = scan_game(&game, Some(&exe));
    assert_eq!(scan["chosen"]["bitness"], 32, "{scan}");
    assert_eq!(scan["chosen"]["apiLabel"], "DirectX 11", "{scan}");
    let config = json!({"gameDir":game,"exePath":exe,"payloadDir":runtime::view_path(&profile),"userDataDir":profile,"resources":tmp.path(),
        "detectedHardware":{"gpu":{"name":"NVIDIA GeForce RTX 4070 Laptop GPU","driver":"617.42","nvidiaPresent":true}},
        "resourcePreset":"saving","neuralMode":"latest_compatible","mfgMode":"x3","runtimeStack":"oct2026-310.9.16"});
    let request = json!({"kind":"enhanced","config":config,"route":"feeder","target":scan["chosen"],"scan":scan});
    populate(&source, &profile, &request)?;
    let run = |input: &Value| reviewed(&game, &profile, &exe, input);
    let result = run(&config)?;
    assert_eq!(result["feederDeployed"], true);
    assert_eq!(result["mfgResult"]["skipped"], true);
    assert_eq!(result["mfgResult"]["requestedMode"], "x3");
    assert_eq!(result["mfgResult"]["mode"], "off");
    let manifest = Transaction::begin(&game, true)?.active_manifest()?.unwrap();
    assert_eq!(manifest["route"], "feeder");
    assert_eq!(manifest["resourcePreset"], "saving");
    assert!(game.join("host64/dlss5-feed-host64.exe").is_file());
    assert!(game.join("host64/nvngx_dlssnr.dll").is_file());
    assert!(!game.join("nvngx_dlssnr.dll").exists());
    assert!(!game.join("renodx-mfgunlock.addon64").exists());
    assert_eq!(
        sha256(&game.join("dlss5-feed.addon32"))?,
        sha256(&source.join("enhanced/feeder-1.19.0/dlss5-feed.addon32"))?
    );
    run(&Value::Null)?;
    assert!(!game.join(MANIFEST).exists());
    assert!(!game.join("host64").exists());
    assert!(!game.join("dlss5-feed.addon32").exists());
    assert!(exe.is_file());
    Ok(())
}

#[test]
#[ignore = "requires a complete NEURALFRAME_TEST_PAYLOAD_DIR"]
fn monitor_edits_need_no_payload_and_restore_keeps_the_players_fields() -> Result<()> {
    use crate::hardware::enhanced::ini;
    let source = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").unwrap());
    let tmp = tempfile::tempdir()?;
    let game = tmp.path().join("Game");
    let profile = tmp.path().join("profile");
    let exe = game.join("Game.exe");
    let file = game.join("ReShade.ini");
    let addon = game.join("dlss5-zh-cn.addon64");
    let payload = runtime::view_path(&profile);
    let section = "DLSS5Swapper.HUD";
    fs::create_dir(&game)?;
    fs::create_dir(&profile)?;
    write_game(&exe, 64, b"D3D12CreateDevice");
    fs::write(
        &file,
        b"[DLSS5Swapper.HUD]\r\nMode=0\r\nCorner=1\r\n[User]\r\nPlayer=original\r\n",
    )?;
    let mut config = json!({"gameDir":game,"exePath":exe,"payloadDir":payload,"userDataDir":profile,"resources":tmp.path(),
        "performanceMonitor":{"install":true,"mode":1,"corner":2}});
    let run = |input: &Value| reviewed(&game, &profile, &exe, input);
    populate(&source, &profile, &json!({"kind":"enhanced","route":"hud"}))?;
    let installed = run(&config)?;
    assert_eq!(installed["restartRequired"], true);
    assert_eq!(ini::get(&ini::read(&file), section, "Mode"), Some("1"));
    assert_eq!(ini::get(&ini::read(&file), section, "Corner"), Some("2"));
    let bytes = sha256(&addon)?;
    fs::rename(&payload, tmp.path().join("offline"))?;
    config["performanceMonitor"] = json!({"corner":3});
    run(&config)?;
    assert_eq!(sha256(&addon)?, bytes);
    let body = ini::read(&file);
    assert_eq!(ini::get(&body, section, "Mode"), Some("1"));
    assert_eq!(ini::get(&body, section, "Corner"), Some("3"));
    let changed = ini::set(
        &ini::set(&body, "User", "Player", "edited"),
        section,
        "Mode",
        "2",
    );
    fs::write(&file, changed)?;
    run(&Value::Null)?;
    let restored = ini::read(&file);
    assert_eq!(ini::get(&restored, "User", "Player"), Some("edited"));
    assert_eq!(ini::get(&restored, section, "Mode"), Some("2"));
    assert_eq!(ini::get(&restored, section, "Corner"), Some("1"));
    assert!(!game.join(MANIFEST).exists());
    assert!(!addon.exists());
    Ok(())
}
