//! Only the trusted receipt can authorize work outside the game. Never
//! replay a registration command recovered from a journal. Resume only the
//! independently verifiable cleanup of a previously owned registration.
use super::*;
use crate::storage::{
    deployment::binary,
    registration::{self, delta, miles, vulkan},
    transaction::MANIFEST,
    wuwa,
};
use anyhow::ensure;
use serde_json::Value;

const BAD_HANDOFF: &str = "errBackendRecovery";

pub(super) fn handoff(tx: &mut Transaction, profile: &Path, state: &mut Value) -> Result<()> {
    let root = tx.root().to_owned();
    let binding = journal::handoff(&root, Some(state))?;
    let current = &binding["current"];
    crate::hardware::enhanced::assert_owned_files(tx, current)?;
    delta::check(&root, current, true)?;
    registration::checked_registry(profile, &root, current)?;
    vulkan::checked_layer(profile, current)?;
    let live = tx.safe(MANIFEST)?;
    let entry = rows(&state["files"])
        .iter()
        .find(|r| {
            tx.safe(text(&r["rel"]))
                .is_ok_and(|f| key(&f) == key(&live))
        })
        .ok_or_else(|| interrupted(BAD_HANDOFF))?;
    let prior = if entry["existed"] == true {
        journal::read_receipt(&root, &tx.safe(text(&entry["snapshot"]))?)?
    } else {
        Value::Null
    };
    let old_registry = prior["legacyRegistry"].is_object() && current["legacyRegistry"].is_null();
    let old_delta = prior["route"] == "sm86-delta"
        && prior["graphicsRoute"]["deltaCache"]["owned"] == true
        && prior["graphicsRoute"]["deltaCache"]["id"]
            != current["graphicsRoute"]["deltaCache"]["id"];
    let mut actions = Vec::new();
    if state["version"] == 1 {
        if old_registry {
            actions.push("legacy-registry".to_owned())
        }
        if old_delta {
            actions.push("delta-cache".to_owned())
        }
    } else {
        for action in state["cleanup"]
            .as_array()
            .ok_or_else(|| interrupted(BAD_HANDOFF))?
        {
            let action = text(action).to_owned();
            ensure!(!actions.contains(&action), interrupted(BAD_HANDOFF));
            actions.push(action);
        }
    }
    for task in &actions {
        match task.as_str() {
            "legacy-registry" if old_registry => {
                registration::checked_registry(profile, &root, &prior)?;
            }
            "delta-cache" if old_delta => delta::check(&root, &prior, true)?,
            _ => return Err(interrupted(BAD_HANDOFF)),
        }
    }
    journal::preserve_external(tx, state)?;
    for task in actions {
        if task == "legacy-registry" {
            registration::detach_registry(tx, profile, &prior)?
        } else {
            delta::detach(tx, &prior, true)?
        }
        if state["version"] == 2 {
            state["cleanup"]
                .as_array_mut()
                .ok_or_else(invalid)?
                .remove(0);
            if !tx.preview() {
                journal::publish_json(&tx.safe(PENDING)?, state)?
            }
        }
    }
    ensure!(
        tx.is_file(&live) && tx.digest(&live)? == binding["manifestSha256"],
        interrupted(BAD_HANDOFF)
    );
    Ok(())
}

#[derive(Default)]
pub(super) struct Detach {
    layer: bool,
    registry: bool,
    delta: bool,
    miles: bool,
}

impl Detach {
    pub fn check(
        tx: &Transaction,
        profile: &Path,
        manifest: &Value,
        archived: bool,
    ) -> Result<Self> {
        if archived {
            return Ok(Self::default());
        }
        Ok(Self {
            layer: vulkan::checked_layer(profile, manifest)?.is_some(),
            registry: registration::checked_registry(profile, tx.root(), manifest)?.is_some(),
            delta: manifest["route"] == "sm86-delta"
                && manifest["graphicsRoute"]["deltaCache"]["owned"] == true,
            miles: miles::needs_detach(tx.root(), manifest),
        })
    }
    pub fn required(&self) -> bool {
        self.layer || self.registry || self.delta || self.miles
    }
    pub fn phase(&self) -> &'static str {
        if self.registry || self.delta || self.miles {
            "detach-external"
        } else {
            "detach-vulkan"
        }
    }
    pub fn apply(&self, tx: &mut Transaction, profile: &Path, manifest: &Value) -> Result<()> {
        if self.layer {
            vulkan::detach(tx, profile, manifest)?;
        }
        if self.delta {
            delta::detach(tx, manifest, false)?
        }
        if self.miles {
            miles::detach(tx)?
        }
        if self.registry {
            registration::detach_registry(tx, profile, manifest)?
        }
        Ok(())
    }
}

pub(super) fn observed(
    tx: &Transaction,
    checkpoint: &Value,
    before: Option<&HashMap<String, String>>,
) -> Result<HashMap<String, String>> {
    let mut observations = HashMap::new();
    if checkpoint.is_object() {
        if !tx.preview() {
            ensure!(
                journal::verify_checkpoint(tx.root())?.as_ref() == Some(checkpoint),
                interrupted(BAD_HANDOFF)
            );
        }
        return Ok(observations);
    }
    let live = tx
        .active_manifest()?
        .ok_or_else(|| interrupted(BAD_HANDOFF))?;
    ensure!(
        matches!(
            text(&live["restorePhase"]),
            "detach-vulkan" | "detach-external"
        ),
        interrupted("活动清单未处于预期的外部清理阶段。")
    );
    let mut manifest = wuwa::restore_manifest(tx, &live, false, false)?;
    migrate_off(&mut manifest);
    optiscaler::preserve_tuned_config(tx, &mut manifest, false)?;
    optiscaler::shared::recover_legacy(tx, &mut manifest)?;
    let mut originals = HashSet::new();
    for item in rows(&manifest["replaced"]) {
        let rel = text(&item["rel"]);
        let path = tx.safe(rel)?;
        originals.insert(key(&path));
        if optiscaler::shared::external(tx, &manifest, item)? || files::shared(tx, &manifest, rel) {
            continue;
        }
        ensure!(
            tx.is_file(&path),
            interrupted(format!("外部清理继续前目标原件缺失或异常：{rel}"))
        );
        let name = key(Path::new(rel));
        let hash = tx.digest(&path)?;
        let installed = journal::installed(&manifest, rel).and_then(Value::as_str);
        if installed != Some(&hash) && item["kind"] == "config" && !binary(rel) {
            continue;
        }
        let expected = match item["originalSha256"]
            .as_str()
            .or_else(|| live["restoreTargetHashes"][&name].as_str())
        {
            Some(hash) => hash.to_owned(),
            None => checked_original_hash(tx, &manifest, item)?,
        };
        let patch =
            journal::valid_hash(&item["originalSha256"]) && installed.is_some_and(|v| v != hash);
        ensure!(
            expected == hash || (patch && before.is_none_or(|seen| seen.get(&name) == Some(&hash))),
            interrupted(format!("外部清理期间目标文件与已还原原件不一致：{rel}"))
        );
        observations.insert(name, hash);
    }
    for value in rows(&manifest["added"]) {
        let rel = text(value);
        let path = tx.safe(rel)?;
        if originals.contains(&key(&path)) || files::shared(tx, &manifest, rel) {
            continue;
        }
        ensure!(
            !tx.exists(&path),
            interrupted(format!("外部清理继续前应移除的文件仍然存在：{rel}"))
        );
    }
    Ok(observations)
}
