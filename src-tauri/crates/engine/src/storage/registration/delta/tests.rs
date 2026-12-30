use super::*;

fn record(cache: &Cache, manager: &str) -> Value {
    json!({"schema":1,"manager":manager,"id":cache.id,"exe":cache.exe})
}

#[test]
fn copied_game_foreign_owner_and_incomplete_registration_are_distinct() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let local = tmp.path().join("local");
    let cache = Cache::at(&local, &tmp.path().join("Game.exe"))?;
    let copied = Cache::at(&local, &tmp.path().join("copy/Game.exe"))?;
    let receipt = json!({"id":cache.id,"owned":true});
    assert!(!cache.owned_by(&receipt, true)?);
    assert!(!copied.owned_by(&receipt, false)?);
    assert!(copied.owned_by(&receipt, true).is_err());
    fs::create_dir_all(&cache.folder)?;
    fs::write(cache.folder.join("player.cfg"), b"player")?;
    assert!(cache.owned_by(&receipt, true).is_err());
    write_json(&cache.owner, &record(&cache, "other"))?;
    assert!(!cache.owned_by(&receipt, false)?);
    assert!(cache.owned_by(&receipt, true).is_err());
    write_json(&cache.owner, &record(&copied, "NeuralFrame"))?;
    assert!(cache.owned_by(&receipt, false).is_err());
    write_json(&cache.owner, &record(&cache, "NeuralFrame"))?;
    assert!(cache.owned_by(&receipt, true)?);
    Ok(())
}

#[test]
#[ignore = "requires a complete NEURALFRAME_TEST_PAYLOAD_DIR"]
fn removing_a_delta_cache_preserves_user_files_and_edited_dlls() -> Result<()> {
    let payload = PathBuf::from(std::env::var_os("NEURALFRAME_TEST_PAYLOAD_DIR").unwrap());
    let tmp = tempfile::tempdir()?;
    let game = tmp.path().join("game");
    fs::create_dir(&game)?;
    let cache = Cache::at(&tmp.path().join("local"), &game.join("Game.exe"))?;
    let revision = cache.folder.join("Streamline-2.14.16-13c73ca2332d375e");
    fs::create_dir_all(&revision)?;
    write_json(&cache.owner, &record(&cache, "NeuralFrame"))?;
    let managed = revision.join("sl.common.dll");
    let modified = revision.join("sl.interposer.dll");
    let custom = revision.join("player.ini");
    fs::copy(
        payload.join("enhanced/streamline-2.14.16/sl.common.dll"),
        &managed,
    )?;
    fs::write(&modified, b"edited")?;
    fs::write(&custom, b"player")?;
    let mut preview = Transaction::begin_restore(&game, true)?;
    remove_verified_files(&mut preview, &cache)?;
    assert!(!preview.exists(&managed));
    assert!(preview.exists(&modified) && preview.exists(&custom) && preview.exists(&cache.owner));
    assert!(managed.exists());
    let mut tx = Transaction::begin_restore(&game, false)?;
    remove_verified_files(&mut tx, &cache)?;
    assert!(!managed.exists());
    assert_eq!(fs::read(&modified)?, b"edited");
    assert_eq!(fs::read(&custom)?, b"player");
    assert!(cache.owner.exists());
    fs::remove_file(&modified)?;
    fs::remove_file(&custom)?;
    remove_verified_files(&mut tx, &cache)?;
    assert!(!cache.folder.exists());
    Ok(())
}
