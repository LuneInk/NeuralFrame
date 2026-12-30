//! Restore is intentionally split at the external-cleanup boundary. Commit
//! game files first, leave an authenticated, retryable active receipt, then
//! retire it only after shared ownership has been released and rechecked.
use super::*;
use crate::storage::{backend, registration::into_journal, transaction::MANIFEST};
use anyhow::ensure;
use chrono::Utc;
use std::path::PathBuf;
use uuid::Uuid;

fn recover(tx: &mut Transaction, profile: &Path) -> Result<Value> {
    let marker = tx.safe(PENDING)?;
    if !tx.check_recovery()? {
        return Ok(Value::Null);
    }
    let mut response = journal::restore_pending(tx, &format!("restore-{}", Uuid::new_v4()))?;
    if response == false {
        return Ok(Value::Null);
    }
    let outcome = if response["external"].is_object() {
        external::handoff(tx, profile, &mut response["external"])?;
        json!({"expectManifest":true})
    } else {
        ensure!(
            response["result"].is_object(),
            interrupted("errBackendRecovery")
        );
        response["result"].take()
    };
    if !tx.preview() {
        fs::remove_file(marker)?;
        let _ = journal::cleanup(
            tx.root(),
            text(&response["folder"]),
            response["count"].as_u64().unwrap_or_default() as u32,
        );
    }
    Ok(outcome)
}

fn clear(root: &Path, checkpoint: &Value) -> Result<()> {
    let current = journal::verify_checkpoint(root)?;
    ensure!(
        current.as_ref() == Some(checkpoint),
        interrupted("还原检查点在清理前已变化。")
    );
    fs::remove_file(child(root, CHECKPOINT)?)?;
    journal::remove_copies(root, checkpoint)?;
    Ok(())
}
fn schedule_clear(tx: &mut Transaction, checkpoint: Value) {
    if checkpoint.is_null() || tx.preview() {
        return;
    }
    let root = tx.root().to_owned();
    tx.after_commit(move || clear(&root, &checkpoint).map_err(into_journal));
}

fn retire(tx: &mut Transaction, manifest: &Value) -> Result<Value> {
    let mut retired = manifest.clone();
    optiscaler::preserve_tuned_config(tx, &mut retired, false)?;
    if &retired != manifest {
        tx.save_manifest(&retired)?
    }
    let file = tx.safe(MANIFEST)?;
    let hash = tx.digest(&file)?;
    let mut stamp = Utc::now().timestamp_millis();
    let (name, path) = loop {
        let name = format!("manifest.json.done-{stamp}");
        let path = tx.safe(&format!("{BACKUP}/{name}"))?;
        if !tx.exists(&path) {
            break (name, path);
        }
        stamp += 1;
    };
    // Reserve the archive name without overwriting a concurrently created
    // receipt, then bind deletion of the active name to the exact same bytes.
    tx.write_vacant(&path, &tx.read(&file)?)?;
    ensure!(
        tx.digest(&path)? == hash,
        interrupted("归档清单写入期间内容已变化。")
    );
    tx.guarded_remove(&file, &json!(hash))?;
    Ok(json!({"name":name,"sha256":hash}))
}

fn mark(tx: &mut Transaction, checkpoint: &Value, details: &Value) -> Result<Value> {
    if checkpoint.is_null() {
        return Ok(Value::Null);
    }
    let committed = journal::committed(tx.root(), checkpoint, details)?;
    tx.write_json(&tx.safe(CHECKPOINT)?, &committed)?;
    Ok(committed)
}
type Finish = Box<dyn FnOnce(&mut Transaction) -> Result<()> + Send>;
fn finalize(tx: &mut Transaction, finish: Finish) {
    tx.before_commit(move |tx| finish(tx).map_err(into_journal));
}

struct Handoff {
    detach: external::Detach,
    profile: PathBuf,
    manifest: Value,
    checkpoint: Value,
    expected: String,
    finish: Finish,
}
impl Handoff {
    fn apply(self, tx: &mut Transaction) -> Result<()> {
        let live = tx.safe(MANIFEST)?;
        tx.assert_file_state(&live, &json!(self.expected))?;
        let before = external::observed(tx, &self.checkpoint, None)?;
        self.detach.apply(tx, &self.profile, &self.manifest)?;
        tx.assert_file_state(&live, &json!(self.expected))?;
        external::observed(tx, &self.checkpoint, Some(&before))?;
        tx.save_manifest(&self.manifest)?;
        let archive = retire(tx, &self.manifest)?;
        let final_checkpoint = mark(
            tx,
            &self.checkpoint,
            &json!({"retiredArchive":archive,"detachPending":false,
            "removed":self.checkpoint["removed"],"shared":self.checkpoint["shared"]}),
        )?;
        finalize(tx, self.finish);
        schedule_clear(tx, final_checkpoint);
        Ok(())
    }
    fn schedule(self, tx: &mut Transaction) -> Result<()> {
        if tx.preview() {
            return self.apply(tx);
        }
        let root = tx.root().to_owned();
        let choices = tx.reviewed_restore_choices.clone();
        tx.after_commit(move || {
            let mut next = Transaction::begin_restore(&root, false)?;
            next.reviewed_restore_choices = choices;
            self.apply(&mut next).map_err(into_journal)?;
            next.commit()
        });
        Ok(())
    }
}

fn field<'a>(checkpoint: &'a Value, name: &str, recovered: &'a Value, fallback: &str) -> &'a Value {
    checkpoint.get(name).unwrap_or(&recovered[fallback])
}
fn raw_receipt(tx: &Transaction) -> Result<Option<Value>> {
    let path = tx.safe(MANIFEST)?;
    if !tx.exists(&path) {
        return Ok(None);
    }
    let data = tx.read_json(&path).map_err(|_| invalid())?;
    ensure!(
        data["version"] == 1 && data["added"].is_array() && data["replaced"].is_array(),
        invalid()
    );
    Ok(Some(data))
}
pub fn run(tx: &mut Transaction, profile: &Path, log: &mut dyn FnMut(Value)) -> Result<Value> {
    run_with_finish(tx, profile, log, |_| Ok(()))
}

/// Run selection cleanup exactly once in the transaction which retires
/// the active receipt. A retry of an already committed cleanup skips it.
pub fn run_with_finish(
    tx: &mut Transaction,
    profile: &Path,
    log: &mut dyn FnMut(Value),
    finish: impl FnOnce(&mut Transaction) -> Result<()> + Send + 'static,
) -> Result<Value> {
    let finish: Finish = Box::new(finish);
    ensure!(!tx.started(), invalid());
    let recovered = recover(tx, profile)?;
    if !recovered.is_null() {
        log(json!({"code":"backendRecovered","params":{}}))
    }
    let mut checkpoint = if tx.preview() && recovered["restoreCheckpoint"].is_object() {
        recovered["restoreCheckpoint"].clone()
    } else {
        journal::verify_checkpoint(tx.root())?.unwrap_or_default()
    };
    if checkpoint["phase"] == "committed" && checkpoint["detachPending"] != true {
        tx.notice("上次还原已完成，本次仅清理剩余的还原检查点与安全副本，不会改写游戏文件。");
        schedule_clear(tx, checkpoint);
        return Ok(json!({"ok":true,"finishRestore":false}));
    }
    let expected = rows(field(
        &checkpoint,
        "originals",
        &recovered,
        "restoreOriginals",
    ));
    let reference = field(&checkpoint, "archiveRestore", &recovered, "archiveRestore");
    if checkpoint["phase"] != "committed" {
        for item in expected {
            let file = tx.safe(text(&item["backup"]))?;
            ensure!(
                tx.is_file(&file) && tx.digest(&file)? == item["sha256"],
                interrupted(format!(
                    "原始文件备份与中断记录不一致：{}",
                    text(&item["rel"])
                ))
            );
        }
    }
    let old = raw_receipt(tx)?;
    if old.is_none() && !recovered.is_null() && reference.is_null() && checkpoint.is_null() {
        ensure!(
            recovered["expectManifest"] != true,
            interrupted("errBackendRecovery")
        );
        if archive::recoverable(tx)?.is_some() {
            if tx.preview() {
                tx.notice("旧恢复记录缺少归档还原身份，本次仅撤销上次中断的操作；完成后仍检测到历史归档残留，请重新预览并再次确认还原。");
                return Ok(json!({"ok":true,"finishRestore":false}));
            }
            return Err(JournalError::Rejected("errArchiveConfirmRequired",
                "已撤销上次中断的操作，但旧恢复记录缺少归档还原身份，尚未还原历史归档文件。请重新检查并再次确认还原。".into()).into());
        }
        finalize(tx, finish);
        return Ok(json!({"ok":true,"finishRestore":true}));
    }
    let archived = old.is_none();
    ensure!(
        archived || (reference.is_null() && checkpoint["kind"] != "archive"),
        interrupted("检测到与归档还原检查点冲突的活动部署清单，已保留两边现场。")
    );
    if checkpoint["kind"] == "live" {
        let pin = if checkpoint["phase"] == "committed" && checkpoint["detachPending"] == true {
            "detachManifestSha256"
        } else {
            "manifestSha256"
        };
        ensure!(
            !archived && checkpoint[pin] == tx.digest(&tx.safe(MANIFEST)?)?,
            interrupted("部署清单缺失或与还原检查点不一致。")
        );
    }
    let (mut manifest, source) = if let Some(live) = old {
        (live, Value::Null)
    } else {
        let archive = if reference.is_object() {
            verified_archive(tx, reference, expected)?
        } else {
            archive::recoverable(tx)?
                .ok_or_else(|| JournalError::Rejected("errNoBackup", "errNoBackup".into()))?
        };
        let digest = tx.digest(Path::new(text(&archive["path"])))?;
        tx.archive_restore(&json!({"name":archive["name"],"sha256":digest}))?;
        let receipt = &archive["manifest"];
        log(
            json!({"code":"restoreRecovered","params":{"date":receipt["date"],"route":receipt["route"]}}),
        );
        (receipt.clone(), archive["rawManifest"].clone())
    };
    let detach = external::Detach::check(tx, profile, &manifest, archived)?;
    let waiting = detach.required()
        && matches!(
            text(&manifest["restorePhase"]),
            "detach-vulkan" | "detach-external"
        );
    ensure!(
        checkpoint["phase"] != "committed" || checkpoint["detachPending"] != true || waiting,
        interrupted("活动清单未处于预期的外部清理阶段。")
    );
    let object = manifest.as_object_mut().ok_or_else(invalid)?;
    object.shift_remove("restorePhase");
    object.shift_remove("restoreTargetHashes");
    if !waiting {
        tx.start()?;
        if !archived && let Err(error) = backend::save_profile(tx, &manifest) {
            log(json!({"code":"restoreProfileWarning","params":{"error":error.to_string()}}))
        }
        let options = RestoreOptions {
            archived,
            bind_originals: true,
            expected,
            added: rows(&checkpoint["restoreAdded"]),
        };
        let summary = restore_files(
            tx,
            if archived { &source } else { &manifest },
            &options,
            log,
        )?;
        let mut details = json!({"detachPending":detach.required(),"removed":summary["removed"],"shared":summary["sharedRestores"]});
        if detach.required() {
            let mut pinned = manifest.clone();
            let mut hashes = json!({});
            for item in rows(&summary["directRestores"]) {
                hashes[key(Path::new(text(&item["rel"])))] = item["sha256"].clone();
            }
            pinned["restoreTargetHashes"] = hashes;
            pinned["restorePhase"] = json!(detach.phase());
            tx.save_manifest(&pinned)?;
            details["detachManifestSha256"] = json!(tx.digest(&tx.safe(MANIFEST)?)?);
        } else if !archived {
            details["retiredArchive"] = retire(tx, &manifest)?;
        }
        checkpoint = mark(tx, &checkpoint, &details)?;
    }
    if detach.required() {
        let expected = tx.digest(&tx.safe(MANIFEST)?)?;
        Handoff {
            detach,
            profile: profile.to_owned(),
            manifest: manifest.clone(),
            checkpoint,
            expected,
            finish,
        }
        .schedule(tx)?;
    } else {
        finalize(tx, finish);
        schedule_clear(tx, checkpoint);
    }
    if manifest["vulkanLayer"].is_object() && manifest["vulkanLayer"]["owned"] != true {
        log(json!({"code":"vulkanLayerKept","params":{}}))
    }
    log(
        json!({"code":"restoreDone","params":{"date":manifest["date"],"route":manifest["route"],"game":manifest["game"],
        "replaced":rows(&manifest["replaced"]).len(),"added":rows(&manifest["added"]).len()}}),
    );
    Ok(json!({"ok":true,"inventoryManifest":manifest,"finishRestore":true}))
}
