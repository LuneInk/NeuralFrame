use super::*;
use neuralframe_engine::{
    hardware::enhanced,
    library::{details::Inspection, inspection},
    storage::transaction::MANIFEST,
};
use std::fs;

#[test]
fn unavailable_and_empty_games_preserve_the_distinct_desktop_responses() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let backend = Backend::open(root, root.to_owned())?;
    let missing = root.join("MovedGame");
    let invalid = json!({"ok":false,"message":"无效的游戏目录"});
    assert_eq!(
        status_response(
            &missing,
            crate::games::validate_root(&missing).map(|_| Value::Null)
        ),
        invalid
    );
    assert_eq!(
        status_response(&missing, Err(anyhow::anyhow!("SELECTION_SUPERSEDED"))),
        json!({"ok":false,"cancelled":true})
    );
    let probe = |dir: &Path| runtime_response(&backend, dir, runtime::inspect(dir));
    assert_eq!(probe(Path::new("relative")), invalid);
    let dir = root.join("EmptyGame");
    fs::create_dir(&dir)?;
    for path in [&dir, &missing] {
        let runtime = probe(path);
        assert_eq!(runtime["ok"], true);
        assert_eq!(runtime["processState"], "unreadable");
        assert_eq!(runtime["nr"]["label"], "未定位游戏可执行文件");
        assert_eq!(runtime["mfg"], runtime["nr"]);
        assert!(runtime["process"].is_null());
        assert!(runtime.get("lastApplied").is_none());
        for key in ["warnings", "evidence", "modules"] {
            assert_eq!(runtime[key], json!([]));
        }
    }
    let options = json!({"userDataDir":root,"payloadDir":root.join("Payload"),
        "detectedHardware":{"gpu":{"name":"NVIDIA GeForce RTX 4070","driver":"580.90",
            "vramTotalMB":12288,"nvidiaPresent":true}}});
    let inspect = || {
        crate::games::validate_root(&dir).unwrap();
        let scan = inspection::browse_game(&dir, root);
        let inspection = Inspection::prepare(&dir, scan, &json!({}));
        status_response(&dir, enhanced::status(&dir, &inspection.scan, &options))
    };
    let empty = inspect();
    assert_eq!(empty["ok"], false);
    assert_eq!(empty["gameDir"], json!(dir));
    assert_eq!(empty["graphicsApi"], "Unknown");
    assert!(empty["diagnostics"].is_object());
    assert!(empty["diagnostics"].get("preflightId").is_none());
    assert!(empty.get("message").is_none());
    for key in ["exePath", "bitness", "installedRoute"] {
        assert_eq!(empty.get(key), Some(&Value::Null));
    }
    let manifest = dir.join(MANIFEST);
    fs::create_dir_all(manifest.parent().unwrap())?;
    fs::write(manifest, br#"{"version":2,"added":[],"replaced":[]}"#)?;
    assert_eq!(inspect(), json!({"ok":false,"message":"errBackupInvalid"}));
    Ok(())
}

#[test]
fn an_executable_alias_keeps_route_and_diagnostics_but_a_different_game_does_not() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let game = tmp.path().join("Game");
    let manifest = game.join(MANIFEST);
    fs::create_dir_all(manifest.parent().unwrap())?;
    fs::create_dir(game.join("Bin"))?;
    fs::write(
        &manifest,
        serde_json::to_vec(&json!({
            "version":1,"route":"sm86","game":{"exe":r"Bin\Game.exe","api":"dxgi"},
            "replaced":[],"added":[],"hardwareProfile":"rtx50_desktop",
            "graphicsRoute":{"files":{},"settings":[],"neural":false}
        }))?,
    )?;
    let options = json!({"userDataDir":tmp.path(),"payloadDir":tmp.path().join("Payload"),
        "detectedHardware":{"gpu":{"name":"NVIDIA GeForce RTX 4070","driver":"580.90",
            "vramTotalMB":12288,"nvidiaPresent":true}}});
    let inspect = |name: &str| {
        let path = tmp.path().join(r"Previous\..\GAME\Bin").join(name);
        let exe =
            json!({"path":path,"name":name,"bitness":64,"api":"dxgi","apiLabel":"DirectX 12"});
        let scan = json!({"chosen":exe,"exeCandidates":[exe],"hasBackup":true});
        status_response(&game, enhanced::status(&game, &scan, &options))
    };
    let current = inspect("Game.exe");
    assert_eq!(current["ok"], true, "{current}");
    assert_eq!(current["installedRoute"], "sm86");
    assert_eq!(current["graphicsRoute"]["route"], "sm86");
    assert_eq!(current["hardwareProfile"], "rtx50_desktop");
    let id = current["diagnostics"]["preflightId"].as_str().unwrap();
    let other = inspect("Other.exe");
    assert_eq!(other["ok"], true);
    assert!(other["installedRoute"].is_null() && other["graphicsRoute"].is_null());
    assert_ne!(other["hardwareProfile"], "rtx50_desktop");
    assert_ne!(other["diagnostics"]["preflightId"], id);
    Ok(())
}

#[test]
fn running_game_requires_a_completed_move_before_reporting_last_application() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let profile = tmp.path();
    let backend = Backend::open(profile, profile.to_owned())?;
    let game = profile.join("Game");
    fs::create_dir(&game)?;
    let review = Review::new(profile);
    let applied = json!({"at":"2026-11-20T01:00:00.000Z","restartRequired":true,
        "request":{"config":{"exePath":game.join("Game.exe"),"private":"not sent"}}});
    review.save(
        &game,
        &json!({"version":1,"dir":game,"receipts":{},"lastApplied":applied}),
    )?;
    let live = json!({"ok":true,"processState":"running","process":{"pid":51},
        "warnings":["earlier warning"],"evidence":["sample"]});
    let response = || runtime_response(&backend, &game, Ok(live.clone()));
    let complete =
        json!({"at":applied["at"],"restartRequired":true,"exePath":game.join("Game.exe")});
    assert_eq!(response()["lastApplied"], complete);
    backend.mutate(|state| {
        state["knownGames"] = json!({"old":{"movingTo":profile.join("GAME")}});
        Ok(())
    })?;
    let pending = response();
    assert_eq!(pending["lastApplied"], json!({"at":""}));
    assert_eq!(
        pending["warnings"],
        json!([
            "earlier warning",
            "游戏挪盘记录尚未迁移完成，请刷新游戏库后重试。"
        ])
    );
    for key in ["ok", "process", "processState", "evidence"] {
        assert_eq!(pending[key], live[key]);
    }
    backend.mutate(|state| {
        state["knownGames"] = json!({});
        Ok(())
    })?;
    assert_eq!(response()["lastApplied"], complete);
    fs::write(review.file(&game)?, b"{}")?;
    let corrupted = response();
    assert_eq!(corrupted["lastApplied"], json!({"at":""}));
    assert_eq!(corrupted["warnings"][0], "earlier warning");
    assert!(
        corrupted["warnings"][1]
            .as_str()
            .unwrap()
            .contains("组件记录损坏")
    );
    Ok(())
}
