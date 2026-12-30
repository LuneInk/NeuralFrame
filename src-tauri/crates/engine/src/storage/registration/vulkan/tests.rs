use super::*;
use crate::library::inspection::scan_source;
use tempfile::tempdir;

#[test]
fn invalid_layer_owners_and_unverified_payloads_are_rejected() -> Result<()> {
    let tmp = tempdir()?;
    let dir = tmp.path();
    fs::write(dir.join("installs.json"), r#"{"games":["..\\Games"]}"#)?;
    assert!(users(dir, None).is_err());
    fs::write(dir.join("ReShade64.dll"), b"unverified")?;
    let err = checked_file(dir, "ReShade64.dll").unwrap_err();
    assert!(err.is::<runtime::Missing>());
    assert_eq!(fs::read(dir.join("ReShade64.dll"))?, b"unverified");
    Ok(())
}

#[test]
#[ignore = "requires a complete NEURALFRAME_TEST_PAYLOAD_DIR"]
fn layer_projection_tracks_architecture_and_shared_owners_without_registering() -> Result<()> {
    let payload = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").unwrap());
    let source = scan_source(&payload);
    let src = Path::new(text(&source["feeder"]["vulkanLayerDir"]));
    for (bits, shared) in [(32, false), (64, true)] {
        let tmp = tempdir()?;
        let profile = tmp.path().join("profile");
        let game = tmp.path().join("Game");
        let other = tmp.path().join("Other");
        let target = moves::vulkan_directory(&profile);
        fs::create_dir(&game)?;
        fs::create_dir_all(&target)?;
        let manifest = json!({"vulkanLayer":{"owned":true,"dir":target,"manifest":target.join("ReShade64.json")}});
        let previous = if shared { vec![other.clone()] } else { vec![] };
        save_users(&target, &previous, None)?;
        let mut tx = Transaction::begin(&game, true)?;
        install(&game, &target, src, bits, false, Some(&mut tx))?;
        install(&game, &target, src, bits, true, Some(&mut tx))?;
        let mut expected = previous.clone();
        expected.push(game.clone());
        assert_eq!(users(&target, Some(&tx))?, expected);
        let arches: &[u32] = if bits == 32 { &[64, 32] } else { &[64] };
        let changes = tx.changes()?;
        assert_eq!(changes.len(), 1 + 2 * arches.len());
        assert_eq!(tx.external_steps.len(), arches.len());
        for (i, arch) in arches.iter().enumerate() {
            let dll = format!("ReShade{arch}.dll");
            let file = target.join(format!("ReShade{arch}.json"));
            assert_eq!(
                tx.read_json(&file)?["layer"]["library_path"],
                format!(".\\{dll}")
            );
            let change = changes
                .iter()
                .find(|c| c["path"] == json!(target.join(&dll)))
                .unwrap();
            assert!(change["before"].is_null());
            assert_eq!(change["source"], json!(src.join(&dll)));
            assert_eq!(change["after"]["sha256"], sha256(&src.join(&dll))?);
            assert_eq!(
                tx.external_steps[i],
                json!({"file":"reg.exe","args":["add",KEY,"/v",file,"/t","REG_DWORD","/d","0","/f"]})
            );
        }
        assert_eq!(detach(&mut tx, &profile, &manifest)?, !shared);
        assert_eq!(users(&target, Some(&tx))?, previous);
        assert_eq!(tx.exists(&target.join("ReShade64.dll")), shared);
        assert_eq!(
            tx.external_steps.len(),
            arches.len() + if shared { 0 } else { 2 }
        );
        assert_eq!(users(&target, None)?, previous);
        assert_eq!(fs::read_dir(&target)?.count(), 1);
    }
    Ok(())
}
