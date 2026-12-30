use super::*;
use crate::{
    components::hash,
    storage::transaction::{Transaction, original_path},
};
use ownership::Layer;
use serde_json::json;
use std::fs;

#[test]
fn layered_files_restore_the_immediate_owner_and_preserve_the_original() -> Result<()> {
    for (layer, name) in [
        (Layer::Sr, "nvngx_dlss.dll"),
        (Layer::Mfg, "nvngx_dlssg.dll"),
    ] {
        for original in [false, true] {
            for preview in [true, false] {
                let temp = tempfile::tempdir()?;
                let root = temp.path().join("游戏");
                fs::create_dir(&root)?;
                let target = root.join(name);
                let model = temp.path().join("model.dll");
                let source = temp.path().join("source.dll");
                if original {
                    fs::write(&target, b"initial")?;
                }
                fs::write(&source, b"first owner")?;
                fs::write(&model, b"second owner")?;
                let mut tx = Transaction::begin(&root, preview)?;
                let mut manifest = tx.begin_manifest(&root.join("Game.exe"), "dxgi", true)?;
                tx.copy_tracked(&mut manifest, &source, &target, &json!({"kind":"runtime"}))?;
                let previous = manifest.clone();
                let mut records = json!({});
                layer.install(
                    &mut tx,
                    &mut manifest,
                    &mut records,
                    &model,
                    &target,
                    &json!({"kind":"runtime"}),
                )?;
                assert_eq!(tx.read(&target)?, b"second owner");
                assert_eq!(records[name]["priorAdded"], !original);
                assert_eq!(records[name]["priorReplacement"].is_object(), original);
                layer.release(&mut tx, &mut manifest, &mut records, name)?;
                assert_eq!(records, json!({}));
                assert_eq!(tx.read(&target)?, b"first owner");
                for key in ["installedFileHashes", "replaced", "added"] {
                    assert_eq!(manifest[key], previous[key]);
                }
                if original {
                    assert_eq!(
                        tx.read(&original_path(&root, &manifest, name)?)?,
                        b"initial"
                    );
                }
                tx.save_manifest(&manifest)?;
                tx.commit()?;
                if !preview {
                    assert_eq!(fs::read(&target)?, b"first owner");
                } else if original {
                    assert_eq!(fs::read(&target)?, b"initial");
                } else {
                    assert!(!target.exists());
                }
            }
        }
    }
    Ok(())
}

#[test]
fn release_rejects_foreign_bytes_and_changed_backups_without_writing() -> Result<()> {
    for backup in [true, false] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Game");
        fs::create_dir(&root)?;
        let name = "nvngx_dlss.dll";
        let target = root.join(name);
        let source = tmp.path().join(name);
        fs::write(&target, b"original")?;
        fs::write(&source, b"new")?;
        let mut tx = Transaction::begin(&root, false)?;
        let mut manifest = tx.begin_manifest(&root.join("Game.exe"), "dxgi", false)?;
        let mut records = json!({});
        Layer::Sr.install(
            &mut tx,
            &mut manifest,
            &mut records,
            &source,
            &target,
            &json!({"kind":"runtime"}),
        )?;
        tx.commit()?;
        let file = if backup {
            original_path(&root, &manifest, name)?
        } else {
            target.clone()
        };
        fs::write(&file, b"edited by another manager")?;
        let mut tx = Transaction::begin(&root, false)?;
        assert!(
            Layer::Sr
                .release(&mut tx, &mut manifest, &mut records, name)
                .is_err()
        );
        assert!(!tx.started());
        assert_eq!(fs::read(file)?, b"edited by another manager");
    }
    Ok(())
}

#[test]
fn rollback_removes_an_uncommitted_layer_and_its_receipt() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("Game");
    fs::create_dir(&root)?;
    let target = root.join("nvngx_dlssg.dll");
    let source = temp.path().join("new.dll");
    fs::write(&target, b"original bytes")?;
    fs::write(&source, b"staged")?;
    let mut tx = Transaction::begin(&root, false)?;
    let mut manifest = tx.begin_manifest(&root.join("Game.exe"), "dxgi", true)?;
    Layer::Mfg.install(
        &mut tx,
        &mut manifest,
        &mut json!({}),
        &source,
        &target,
        &json!({}),
    )?;
    assert_eq!(fs::read(&target)?, b"staged");
    tx.rollback()?;
    assert_eq!(fs::read(&target)?, b"original bytes");
    assert!(
        Transaction::begin(&root, true)?
            .active_manifest()?
            .is_none()
    );
    Ok(())
}

#[test]
fn shared_config_restores_only_unchanged_fields_and_keeps_utf16() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let name = "ReShade.ini";
    let file = root.join(name);
    let encode = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    let installed = encode("\u{feff}[HUD]\r\nMode=1\r\nCorner=0\r\n");
    let edited = encode("\u{feff}[HUD]\r\nMode=1\r\nCorner=3\r\n[Custom]\r\nName=玩家\r\n");
    fs::write(&file, &edited)?;
    let manifest = json!({"route":"hud","graphicsRoute":{"shared":{(name):{"created":[],"fields":[
        {"section":"HUD","key":"Mode","before":"2","value":"1"},
        {"section":"HUD","key":"Corner","before":"1","value":"0"}],"installed":hash(installed)}}}});
    let expected = encode("\u{feff}[HUD]\r\nMode=2\r\nCorner=3\r\n[Custom]\r\nName=玩家\r\n");
    for preview in [true, false] {
        let mut tx = Transaction::begin(root, preview)?;
        assert!(is_shared_config(&tx, &manifest, name));
        assert!(restore_shared_config(&mut tx, &manifest, name)?);
        assert_eq!(tx.read(&file)?, expected);
        tx.commit()?;
        assert_eq!(
            fs::read(&file)?,
            if preview { &edited } else { &expected }.as_slice()
        );
    }
    Ok(())
}

#[test]
fn mismatched_live_manifest_cannot_modify_a_second_executable() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut tx = Transaction::begin(tmp.path(), true)?;
    let mut manifest = tx.begin_manifest(&tmp.path().join("Game.exe"), "dxgi", true)?;
    let scan = json!({"chosen":{"path":tmp.path().join("Second.exe"),"bitness":64}});
    for action in [apply_neural, apply_mfg] {
        for (path, code) in [
            (r"Other\..\SECOND.exe", "errPreviewChanged"),
            ("Game.exe", "errSelectedExeMissing"),
        ] {
            let opts = json!({"mode":"off","exePath":tmp.path().join(path)});
            let err = action(&mut tx, &scan, &mut manifest, &opts, &mut |_| {}).unwrap_err();
            assert_eq!(crate::review::response(&err)["code"], code);
        }
    }
    assert!(tx.changes()?.is_empty());
    Ok(())
}

#[test]
fn legacy_sm86_is_limited_to_the_previously_installed_build() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let profile = tmp.path();
    optional::assert_sm86_selection("", &Value::Null, profile)?;
    assert!(optional::assert_sm86_selection("sm86", &Value::Null, profile).is_err());
    optional::assert_sm86_selection("sm86", &json!({"route":"sm86"}), profile)?;
    let current = json!({"route":"sm86","graphicsRoute":{"buildId":"sm86-043"}});
    optional::assert_sm86_selection("sm86-043", &current, profile)?;
    assert!(optional::assert_sm86_selection("sm86", &current, profile).is_err());
    assert!(optional::assert_sm86_selection("sm86-delta", &current, profile).is_err());
    Ok(())
}

#[test]
fn control_rejects_ambiguous_keys_and_above_limit_documents() -> Result<()> {
    for sample in [
        r#"{"multiplier":2,"multiplier":4}"#,
        r#"{"multipli\u0065r":2}"#,
        r#"{"multiplier":2,"extra":{"mode":"follow"}}"#,
    ] {
        assert!(control::parse(sample.as_bytes(), control::CONTROL).is_err());
    }
    assert!(control::parse(&[b' '; 4097], control::CONTROL).is_err());
    let data = json!({"multiplier":2,"mode":"fixed","xemfgFrames":1});
    assert!(control::validate(&data, false, control::CONTROL).is_err());
    control::validate(&data, true, control::CONTROL)?;
    Ok(())
}
