use super::*;
use std::cell::Cell;

struct Mock {
    block: Cell<bool>,
    consent: Cell<bool>,
    prompts: Cell<u32>,
}
impl Default for Mock {
    fn default() -> Self {
        Self {
            block: Cell::new(false),
            consent: Cell::new(true),
            prompts: Cell::new(0),
        }
    }
}
impl Hooks for Mock {
    fn grace_period(&self) {}
    fn consent(&self, _: &Path, _: &Value) -> Result<bool> {
        self.prompts.set(self.prompts.get() + 1);
        Ok(self.consent.get())
    }
    fn checks(&self, _: &Path, _: &Value) -> Result<Vec<Value>> {
        if self.block.get() {
            Ok(vec![
                json!({"level":"block","reason":"blocked","id":"vc","feature":"test"}),
            ])
        } else {
            Ok(vec![])
        }
    }
}
struct Fixture {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    review: Review,
    sessions: Sessions,
    hooks: Mock,
}
impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Game");
        fs::create_dir(&dir).unwrap();
        Self {
            dir,
            review: Review::new(&tmp.path().join("profile")),
            sessions: Sessions::default(),
            hooks: Mock::default(),
            _tmp: tmp,
        }
    }
    fn run(
        &self,
        token: &Value,
        work: impl FnMut(&Value, &mut Transaction) -> Result<Value>,
    ) -> Value {
        self.review
            .run(
                &self.sessions,
                &self.dir,
                &json!({"kind":"install"}),
                token,
                &self.hooks,
                work,
            )
            .unwrap_or_else(|e| response(&e))
    }
}
fn deploy(_: &Value, tx: &mut Transaction) -> Result<Value> {
    tx.write(&tx.safe("dxgi.dll")?, b"planned")?;
    Ok(json!({"ok":true}))
}

#[test]
fn damaged_client_does_not_disable_launcher_resource_protection() {
    let f = Fixture::new();
    let root = f.dir.join("Wuthering Waves Game");
    let client = root.join(wuwa::CLIENT);
    fs::create_dir_all(client.parent().unwrap()).unwrap();
    fs::write(&client, b"partial update").unwrap();
    fs::write(root.join("Wuthering Waves.exe"), b"launcher").unwrap();
    let original = client.parent().unwrap().join("nvngx_dlss.dll");
    fs::write(&original, b"abc").unwrap();
    for indexed in [false, true] {
        if indexed {
            fs::write(root.join("LocalGameResources.json"),
                br#"{"resource":[{"dest":"Client/Binaries/Win64/nvngx_dlss.dll","size":3,"md5":"900150983cd24fb0d6963f7d28e17f72"}]}"#).unwrap();
        }
        let result = f.run(&Value::Null, |_, tx| {
            tx.write(&original, b"planned")?;
            Ok(json!({"ok":true}))
        });
        assert_eq!(result["code"], "errWutheringWaves", "{result}");
        assert_eq!(fs::read(&original).unwrap(), b"abc");
        assert!(!f.dir.join(transaction::BACKUP).exists());
    }
}

#[test]
fn restore_uses_the_receipt_when_only_the_launcher_can_be_observed() -> Result<()> {
    let f = Fixture::new();
    let root = f.dir.join("Custom Client");
    let client = root.join(wuwa::CLIENT);
    let bin = client.parent().unwrap();
    let launcher = root.join("Wuthering Waves.exe");
    fs::create_dir_all(bin)?;
    fs::write(&client, b"partial update")?;
    fs::write(&launcher, b"launcher")?;
    let file = bin.join("nvngx_dlss.dll");
    fs::write(&file, b"abc")?;
    let mut tx = Transaction::begin(&f.dir, false)?;
    let mut manifest = tx.begin_manifest(&client, "dxgi", false)?;
    manifest["route"] = json!("native");
    tx.write_tracked(&mut manifest, &file, b"planned", &json!({"kind":"runtime"}))?;
    tx.commit()?;
    let index = root.join("LocalGameResources.json");
    let write_index = |size| {
        fs::write(&index,json!({"resource":[{"dest":"Client/Binaries/Win64/nvngx_dlss.dll","size":size,"md5":"900150983cd24fb0d6963f7d28e17f72"}]}).to_string())
    };
    let restore = |token: &Value| {
        f.review
            .run(
                &f.sessions,
                &f.dir,
                &json!({"kind":"restore"}),
                token,
                &f.hooks,
                |_, tx| {
                    tx.observed_target_exe = Some(launcher.clone());
                    crate::storage::restore::run(tx, &f.review.profile, &mut |_| {})
                },
            )
            .unwrap_or_else(|err| response(&err))
    };
    write_index(4)?;
    let result = restore(&Value::Null);
    assert_eq!(result["code"], "errWutheringWaves", "{result}");
    assert_eq!(fs::read(&file)?, b"planned");
    write_index(3)?;
    let plan = restore(&Value::Null);
    assert_eq!(plan["ok"], true, "{plan}");
    assert_eq!(fs::read(&file)?, b"planned");
    let restored = restore(&plan["preview"]["token"]);
    assert_eq!(restored["ok"], true, "{restored}");
    assert_eq!(fs::read(&file)?, b"abc");
    assert!(!f.dir.join(transaction::MANIFEST).exists());
    Ok(())
}

#[test]
fn edits_between_confirmation_and_first_capture_are_preserved() -> Result<()> {
    for existing in [true, false] {
        let f = Fixture::new();
        let file = f.dir.join("ReShade.ini");
        let exe = f.dir.join("Game.exe");
        if existing {
            fs::write(&file, b"original")?;
        }
        let deploy = |_: &Value, tx: &mut Transaction| {
            let mut manifest = tx.begin_manifest(&exe, "dxgi", true)?;
            if !tx.preview() {
                fs::write(&file, b"external")?;
            }
            tx.write_tracked(&mut manifest, &file, b"planned", &json!({"kind":"config"}))?;
            Ok(json!({"ok":true}))
        };
        let preview = f.run(&Value::Null, deploy);
        assert_eq!(preview["ok"], true, "{preview}");
        let result = f.run(&preview["preview"]["token"], deploy);
        assert_eq!(result["code"], "errPreviewChanged", "{result}");
        assert_eq!(fs::read(&file)?, b"external");
        assert!(!f.dir.join(transaction::MANIFEST).exists());
        assert!(!f.dir.join(transaction::PENDING).exists());
    }
    Ok(())
}

#[test]
fn a_different_active_receipt_invalidates_an_identical_file_plan() -> Result<()> {
    let f = Fixture::new();
    let mut tx = Transaction::begin(&f.dir, false)?;
    let mut manifest = tx.begin_manifest(&f.dir.join("Game.exe"), "dxgi", true)?;
    tx.save_manifest(&manifest)?;
    tx.commit()?;
    let preview = f.run(&Value::Null, deploy);
    assert_eq!(preview["ok"], true, "{preview}");
    let mut tx = Transaction::begin(&f.dir, false)?;
    manifest["route"] = json!("other-installation");
    tx.save_manifest(&manifest)?;
    tx.commit()?;
    let result = f.run(&preview["preview"]["token"], deploy);
    assert_eq!(result["code"], "errPreviewChanged", "{result}");
    assert!(!f.dir.join("dxgi.dll").exists());
    assert_eq!(
        Transaction::begin(&f.dir, true)?.active_manifest()?,
        Some(manifest)
    );
    Ok(())
}

#[test]
fn a_game_update_during_confirmation_never_writes_into_the_new_build() -> Result<()> {
    let f = Fixture::new();
    let exe = f.dir.join("Game.exe");
    fs::write(&exe, b"Game1")?;
    let install = |args: &Value, tx: &mut Transaction| {
        tx.observed_target_exe = Some(exe.clone());
        if !tx.preview() {
            fs::write(&exe, b"Game2")?;
        }
        deploy(args, tx)
    };
    let preview = f.run(&Value::Null, install);
    assert_eq!(preview["ok"], true, "{preview}");
    let result = f.run(&preview["preview"]["token"], install);
    assert_eq!(result["code"], "errPreviewChanged", "{result}");
    assert_eq!(fs::read(&exe)?, b"Game2");
    assert!(!f.dir.join("dxgi.dll").exists());
    assert!(!f.dir.join(transaction::PENDING).exists());
    Ok(())
}

#[test]
fn confirmed_archive_recovery_is_bound_to_the_reviewed_receipt() -> Result<()> {
    for after_recheck in [false, true] {
        let f = Fixture::new();
        let backup = f.dir.join(transaction::BACKUP);
        fs::create_dir(&backup)?;
        let receipt = backup.join("manifest.json.done-12");
        let residual = f.dir.join("edited.asi");
        fs::write(&residual, b"deployed")?;
        let record = json!({"version":1,"game":{"exe":"Game.exe"},"replaced":[],"added":["edited.asi"],
            "addedDirs":[],"installedFileHashes":{"edited.asi":hash("deployed")}});
        fs::write(&receipt, record.to_string())?;
        let replace = || fs::write(&receipt, serde_json::to_vec_pretty(&record).unwrap());
        let inject = Cell::new(after_recheck);
        let restore = |token: &Value| {
            f.review
                .run(
                    &f.sessions,
                    &f.dir,
                    &json!({"kind":"restore"}),
                    token,
                    &f.hooks,
                    |_, tx| {
                        if !tx.preview() && inject.replace(false) {
                            replace()?;
                        }
                        crate::storage::restore::run(tx, &f.review.profile, &mut |_| {})
                    },
                )
                .unwrap_or_else(|err| response(&err))
        };
        let preview = restore(&Value::Null);
        assert_eq!(preview["ok"], true, "{preview}");
        if !after_recheck {
            replace()?;
        }
        let changed = restore(&preview["preview"]["token"]);
        assert_eq!(changed["code"], "errPreviewChanged", "{changed}");
        assert_eq!(fs::read(&residual)?, b"deployed");
        assert!(!f.dir.join(transaction::PENDING).exists());
        let retry = restore(&Value::Null);
        let result = restore(&retry["preview"]["token"]);
        assert_eq!(result["ok"], true, "{result}");
        assert!(!residual.exists());
        assert!(receipt.exists());
    }
    Ok(())
}

#[test]
fn restore_does_not_consume_an_edit_or_another_operation_after_confirmation() -> Result<()> {
    for conflict in ["player edit", "concurrent install", "untracked write"] {
        let concurrent_install = conflict != "player edit";
        let f = Fixture::new();
        let file = f.dir.join("ReShade.ini");
        let marker = f.dir.join(transaction::PENDING);
        let exe = f.dir.join("Game.exe");
        fs::write(&file, b"original")?;
        let mut install = Transaction::begin(&f.dir, false)?;
        let mut receipt = install.begin_manifest(&exe, "dxgi", true)?;
        install.write_tracked(&mut receipt, &file, b"deployed", &json!({"kind":"config"}))?;
        install.commit()?;
        let inject = Cell::new(true);
        let restore = |token: &Value| {
            f.review
                .run(
                    &f.sessions,
                    &f.dir,
                    &json!({"kind":"restore"}),
                    token,
                    &f.hooks,
                    |_, tx| {
                        if !tx.preview() && inject.replace(false) {
                            if concurrent_install {
                                let mut other = Transaction::begin(&f.dir, false)?;
                                if conflict == "untracked write" {
                                    other.write(&file, b"second install")?;
                                } else {
                                    let mut next = other.begin_manifest(&exe, "dxgi", true)?;
                                    other.write_tracked(
                                        &mut next,
                                        &file,
                                        b"second install",
                                        &json!({"kind":"config"}),
                                    )?;
                                }
                                other.interrupt_for_test();
                            } else {
                                fs::write(&file, b"player")?;
                            }
                        }
                        crate::storage::restore::run(tx, &f.review.profile, &mut |_| {})
                    },
                )
                .unwrap_or_else(|err| response(&err))
        };
        let preview = restore(&Value::Null);
        assert_eq!(preview["ok"], true, "{preview}");
        let result = restore(&preview["preview"]["token"]);
        assert_eq!(result["code"], "errPreviewChanged", "{result}");
        assert_eq!(marker.exists(), concurrent_install);
        assert_eq!(
            fs::read(&file)?,
            if concurrent_install {
                b"second install".as_slice()
            } else {
                b"player".as_slice()
            }
        );
        let retry = restore(&Value::Null);
        if conflict == "untracked write" {
            // A missing installation receipt is ambiguous with an old
            // interrupted restore. Preserve the existing recovery blocker.
            assert_eq!(retry["code"], "errBackendRecovery", "{retry}");
            assert!(marker.exists());
            assert_eq!(fs::read(&file)?, b"second install");
            continue;
        }
        assert_eq!(retry["ok"], true, "{retry}");
        let restored = restore(&retry["preview"]["token"]);
        assert_eq!(restored["ok"], true, "{restored}");
        assert_eq!(fs::read(&file)?, b"original");
        assert!(!marker.exists());
    }
    Ok(())
}

#[test]
fn restore_rechecks_the_choices_it_will_clear_even_if_the_count_has_not_changed() -> Result<()> {
    for after_recheck in [false, true] {
        let f = Fixture::new();
        let selected = Cell::new("first");
        let choices = || json!({"selected":{"optiscaler":selected.get()}});
        let file = f.dir.join("ReShade.ini");
        fs::write(&file, b"player")?;
        let run = |token: &Value| {
            f.review.run(&f.sessions,&f.dir,&json!({"kind":"restore"}),token,&f.hooks,|_, tx| {
                if !tx.preview() && after_recheck {
                    selected.set("another");
                }
                tx.check_restore_choices(|| Ok(choices()))?;
                tx.write(&file,b"restored")?;
                Ok(json!({"ok":true,"finishRestore":true,"clearedSelections":1,"restoreChoices":choices()}))
            }).unwrap_or_else(|err| response(&err))
        };
        let preview = run(&Value::Null);
        assert_eq!(preview["ok"], true, "{preview}");
        assert_eq!(preview["preview"]["clearedSelections"], 1);
        assert!(preview["preview"].get("restoreChoices").is_none());
        if !after_recheck {
            selected.set("another");
        }
        let changed = run(&preview["preview"]["token"]);
        assert_eq!(changed["code"], "errPreviewChanged", "{changed}");
        assert_eq!(fs::read(&file)?, b"player");
        assert!(!f.dir.join(transaction::PENDING).exists());
    }
    Ok(())
}

#[test]
fn no_writes_until_confirmed_and_no_replay_or_drift() {
    let f = Fixture::new();
    let file = f.dir.join("dxgi.dll");
    let preview = f.run(&Value::Null, deploy);
    assert_eq!(preview["ok"], true, "{preview}");
    assert_eq!(preview["preview"]["impact"]["entries"][0]["role"], "loader");
    assert!(!file.exists() && !f.dir.join(transaction::BACKUP).exists());
    let token = &preview["preview"]["token"];
    fs::write(&file, b"third-party").unwrap();
    let result = f.run(token, deploy);
    assert_eq!(result["code"], "errPreviewChanged", "{result}");
    assert_eq!(fs::read(&file).unwrap(), b"third-party");
    assert_eq!(f.run(token, deploy)["code"], "errPreviewExpired");
    let preview = f.run(&Value::Null, deploy);
    let result = f.run(&preview["preview"]["token"], deploy);
    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(fs::read(&file).unwrap(), b"planned");
    let record = f.review.read(&f.dir).unwrap();
    assert_eq!(record["receipts"]["dxgi.dll"]["sha256"], hash("planned"));
    assert!(record["lastApplied"]["restartRequired"] == true);
    assert!(!f.dir.join(transaction::PENDING).exists());
}
#[test]
fn blocked_cannot_be_reused_and_a_new_block_stops_at_preflight() {
    let f = Fixture::new();
    f.hooks.block.set(true);
    let first = f.run(&Value::Null, deploy);
    f.hooks.block.set(false);
    assert_eq!(
        f.run(&first["preview"]["token"], deploy)["code"],
        "errPreviewChanged"
    );
    let clean = f.run(&Value::Null, deploy);
    f.hooks.block.set(true);
    let failed = f.run(&clean["preview"]["token"], deploy);
    assert_eq!(failed["outcome"], "notStarted", "{failed}");
    assert_eq!(f.sessions.last_failure(&f.dir)["phase"], "preflight");
    assert!(!f.dir.join("dxgi.dll").exists());
}
#[test]
fn wrong_binary_rolls_back_to_original_and_keeps_failure_evidence() {
    let f = Fixture::new();
    let file = f.dir.join("dxgi.dll");
    fs::write(&file, b"original").unwrap();
    let action = |_: &Value, tx: &mut Transaction| {
        tx.write(
            &file,
            if tx.preview() {
                b"promised".as_slice()
            } else {
                b"unexpected".as_slice()
            },
        )?;
        Ok(json!({"ok":true}))
    };
    let preview = f.run(&Value::Null, action);
    let result = f.run(&preview["preview"]["token"], action);
    assert_eq!(result["code"], "errDeploymentVerification", "{result}");
    assert_eq!(result["outcome"], "rolledBack", "{result}");
    assert_eq!(result["issues"][0]["phase"], "beforeCommit");
    assert_eq!(fs::read(&file).unwrap(), b"original");
    assert!(!f.dir.join(transaction::PENDING).exists());
    assert_eq!(
        f.sessions.last_failure(&f.dir)["issues"][0]["rel"],
        "dxgi.dll"
    );
}
#[test]
fn risk_dialog_is_once_per_attempt_and_cancellation_never_writes() {
    let f = Fixture::new();
    let action = |r: &Value, tx: &mut Transaction| {
        tx.install_risk = json!({"antiCheat":{"components":["test"]}});
        deploy(r, tx)
    };
    let preview = f.run(&Value::Null, action);
    let id = &preview["preview"]["token"];
    f.hooks.consent.set(false);
    assert_eq!(f.run(id, action)["cancelled"], true);
    f.hooks.consent.set(true);
    assert_eq!(f.run(id, action)["code"], "errPreviewExpired");
    assert_eq!(f.hooks.prompts.get(), 1);
    assert!(!f.dir.join("dxgi.dll").exists());
}
#[test]
fn restored_or_modified_lock_never_silently_loses_protection() {
    let f = Fixture::new();
    let file = f.dir.join("dxgi.dll");
    fs::write(&file, b"old").unwrap();
    let mut record = f.review.read(&f.dir).unwrap();
    record["receipts"]["dxgi.dll"] = json!({"sha256":hash("old"),"source":"old"});
    f.review.save(&f.dir, &record).unwrap();
    f.review.set_lock(&f.dir, true).unwrap();
    let preview = f.run(&Value::Null, deploy);
    assert_eq!(rows(&preview["preview"]["conflicts"]).len(), 1, "{preview}");
    assert_eq!(
        f.run(&preview["preview"]["token"], deploy)["code"],
        "errVersionLocked"
    );
    assert_eq!(fs::read(&file).unwrap(), b"old");
    fs::write(&file, b"external").unwrap();
    let inventory = f.review.inventory(&f.dir).unwrap();
    assert_eq!(inventory["rows"][0]["lockState"], "drift");
    fs::write(f.review.file(&f.dir).unwrap(), b"{").unwrap();
    assert_eq!(f.run(&Value::Null, deploy)["code"], "errComponentRecord");
}
#[test]
fn after_commit_discrepancy_never_claims_recovery_or_reports_success() {
    let f = Fixture::new();
    let file = f.dir.join("dxgi.dll");
    let action = |r: &Value, tx: &mut Transaction| {
        let result = deploy(r, tx)?;
        let dest = file.clone();
        tx.after_commit(move || {
            fs::write(dest, b"after")?;
            Ok(())
        });
        Ok(result)
    };
    let preview = f.run(&Value::Null, action);
    let result = f.run(&preview["preview"]["token"], action);
    assert_eq!(result["outcome"], "changedAfterCommit", "{result}");
    assert_eq!(result["issues"][0]["phase"], "afterCommit");
    assert_eq!(fs::read(&file).unwrap(), b"after");
    assert_eq!(f.review.last_application(&f.dir).unwrap(), Value::Null);
}
#[test]
fn shared_files_respect_the_locks_of_another_game_including_during_restore() {
    let f = Fixture::new();
    let other = f.dir.parent().unwrap().join("Other");
    fs::create_dir(&other).unwrap();
    let layer = f.review.shared.join("ReShade64.dll");
    let mut record = f.review.read(&other).unwrap();
    record["lock"] = json!({"files":{},"sharedFiles":{(layer.to_string_lossy().as_ref()):{"sha256":hash("old")}}});
    f.review.save(&other, &record).unwrap();
    let change =
        json!({"scope":"shared","rel":layer,"action":"replace","after":{"sha256":hash("new")}});
    let conflicts = f
        .review
        .conflicts(&f.dir, &[change], "restore", &mut Pass::default())
        .unwrap();
    assert_eq!(conflicts.len(), 1);
}
