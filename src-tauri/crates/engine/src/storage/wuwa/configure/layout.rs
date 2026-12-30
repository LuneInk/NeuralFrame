//! Two loader generations look for their files in different locations.
//! Keep the original source location in the transaction even after several
//! upgrades and downgrades. A duplicate config requires a user decision.
use super::*;
use crate::storage::{optiscaler::shared::encode, transaction::set_installed_hash};

pub(super) struct Layout {
    control: &'static str,
    other_control: &'static str,
    ui: &'static str,
    other_ui: &'static str,
    migrate_ui: bool,
    track_mod: bool,
    edited_control: bool,
    edited_ui: bool,
    logging: Option<bool>,
}
impl Layout {
    pub fn plan(
        tx: &Transaction,
        initial: &Snapshot,
        manifest: &Value,
        config: &Value,
        engine: &Value,
        previous: &Value,
    ) -> Result<Self> {
        let modern = engine["capabilities"]["modFolder"] == true;
        let old_mod = previous["capabilities"]["modFolder"] == true;
        let (control, other_control, ui, other_ui) = if modern {
            (MOD_CONTROL, CONTROL, MOD_UI, UI)
        } else {
            (CONTROL, MOD_CONTROL, UI, MOD_UI)
        };
        let hashes = &initial.hashes;
        let present = |name: &str| !hashes[name].is_null();
        let owned = |name: &str| tracked(tx, manifest, &initial.files[name]);
        let indexed = initial.index.is_some();
        let owners = &initial.owners;
        ensure!(
            !present(control) || !present(other_control),
            fail(format!(
                "同时检测到 {CONTROL} 与 {MOD_CONTROL}，无法安全合并或覆盖；请先保留需要的一份并移走另一份。"
            ))
        );
        if modern
            && (owners.engine.present || owners.model.present || !owners.signed.is_empty())
            && !initial.links.engine.linked
            && present(other_control)
        {
            return Err(fail(
                "当前 RTXManager 联动使用旧根目录配置，不支持自动迁移到 MFG-Unlocker/。请保留原版本或先在 RTXManager 中还原。",
            ));
        }
        ensure!(
            indexed || !present(other_control) || owned(other_control),
            fail(format!(
                "当前渠道没有官方资源清单，无法迁移来源未确认的旧配置文件：{other_control}"
            ))
        );
        if modern
            || old_mod
            || manifest["mfgUiConfigRel"] == MOD_UI
            || manifest["wuwaModUiEdited"] == true
        {
            ensure!(
                !present(ui) || !present(other_ui),
                fail(format!(
                    "同时检测到 {UI} 与 {MOD_UI}，无法安全合并或覆盖；请先保留需要的一份并移走另一份。"
                ))
            );
        }
        let track_mod = modern || old_mod || manifest["wuwaModControlHash"].is_string();
        let prior_control = if manifest["mfgControlRel"] == MOD_CONTROL {
            MOD_CONTROL
        } else {
            CONTROL
        };
        let prior_ui = if manifest["mfgUiConfigRel"] == MOD_UI {
            MOD_UI
        } else {
            UI
        };
        let changed = |name: &str, hash: &str| {
            manifest[hash].is_string() && present(name) && hashes[name] != manifest[hash]
        };
        let edited_control = manifest["wuwaModControlEdited"] == true
            || changed(prior_control, "wuwaModControlHash");
        let edited_ui = manifest["wuwaModUiEdited"] == true
            || ((old_mod || manifest["wuwaModControlHash"].is_string())
                && changed(prior_ui, "wuwaDiagnosticsHash"));
        let migrate_ui = present(other_ui) && (modern || old_mod);
        ensure!(
            indexed || !migrate_ui || owned(other_ui),
            fail(format!(
                "当前渠道没有官方资源清单，无法迁移来源未确认的界面配置文件：{other_ui}"
            ))
        );
        let logging = config["mfgAdvanced"]["diagnosticLogging"].as_bool();
        if logging.is_some() {
            ensure!(
                engine["capabilities"]["diagnosticLogging"] == true,
                fail("当前独立加载器不支持诊断日志开关，请选择已适配的 1.7.1 或更新版本。")
            );
            ensure!(
                indexed || !present(ui) || owners.hash.is_some() || owned(ui),
                fail(
                    "当前渠道没有官方资源清单，无法确认现有诊断设置的归属；已保留 RTX40MFG-UI.ini。"
                )
            );
        }
        Ok(Self {
            control,
            other_control,
            ui,
            other_ui,
            migrate_ui,
            track_mod,
            edited_control,
            edited_ui,
            logging,
        })
    }
    pub fn apply_ui(
        &self,
        tx: &mut Transaction,
        initial: &Snapshot,
        manifest: &mut Value,
    ) -> Result<()> {
        if !self.migrate_ui && self.logging.is_none() {
            return Ok(());
        }
        for name in [self.ui, self.other_ui] {
            tx.assert_file_state(&initial.files[name], &initial.hashes[name])
                .map_err(|_| fail("RTX40MFG-UI.ini 在准备期间已变化，请重新预览后再应用。"))?;
        }
        let source = if self.migrate_ui {
            self.other_ui
        } else {
            self.ui
        };
        let mut data = if initial.hashes[source].is_null() {
            Vec::new()
        } else {
            tx.read(&initial.files[source])?
        };
        let decoded = ini::decode(&data);
        ensure!(
            data.len() <= 65536
                && (!data.starts_with(&[255, 254]) || data.len().is_multiple_of(2))
                && !decoded.contains('\0'),
            fail("无法读取现有的独立加载器界面设置；已保留 RTX40MFG-UI.ini。")
        );
        if let Some(enabled) = self.logging {
            ensure!(
                encode(&data, &decoded) == data,
                fail("无法无损修改 RTX40MFG-UI.ini 的文件编码，已保留原文件。")
            );
            let edited = ini::set(
                &decoded,
                "Diagnostics",
                "Logging",
                if enabled { "1" } else { "0" },
            );
            data = encode(&data, &edited);
            ensure!(
                data.len() <= 65536,
                fail("独立加载器界面设置超出 64 KiB，已保留原文件。")
            );
        }
        manifest["wuwaDiagnosticsHash"] = write(tx, manifest, initial, self.ui, &data)?;
        if self.migrate_ui {
            remove(tx, manifest, initial, self.other_ui)?;
        }
        Ok(())
    }
    pub fn apply_control(
        &self,
        tx: &mut Transaction,
        initial: &Snapshot,
        manifest: &mut Value,
        settings: &Value,
    ) -> Result<()> {
        for name in [self.control, self.other_control] {
            tx.assert_file_state(&initial.files[name], &initial.hashes[name])
                .map_err(|_| {
                    fail("RTXMFG-Universal.json 在准备期间已变化，请重新预览后再应用。")
                })?;
        }
        let bytes = serde_json::to_vec(settings)?;
        ensure!(
            bytes.len() <= 4096,
            fail("RTXMFG 配置超出加载器的 4096 字节读取上限。")
        );
        let hash = write(tx, manifest, initial, self.control, &bytes)?;
        if initial.owners.engine.present
            || initial.owners.model.present
            || manifest["rtxModelSwap"].is_object()
            || manifest["rtxProxySwap"].is_object()
            || manifest["rtxControlHash"].is_string()
        {
            manifest["rtxControlHash"] = hash.clone();
        }
        if self.track_mod {
            manifest["wuwaModControlHash"] = hash;
        }
        if self.edited_control {
            manifest["wuwaModControlEdited"] = json!(true);
        }
        if self.edited_ui {
            manifest["wuwaModUiEdited"] = json!(true);
        }
        if !initial.hashes[self.other_control].is_null() {
            remove(tx, manifest, initial, self.other_control)?;
        }
        if self.control == CONTROL {
            let dir = child(&initial.bin, "MFG-Unlocker")?;
            if tx.is_dir(&dir) && tx.read_dir(&dir).is_ok_and(|v| v.is_empty()) {
                tx.remove_empty(&dir)?;
            }
        }
        manifest["mfgControlRel"] = json!(self.control);
        if self.logging.is_some() || self.migrate_ui || tx.exists(&initial.files[self.ui]) {
            manifest["mfgUiConfigRel"] = json!(self.ui);
        } else {
            manifest
                .as_object_mut()
                .unwrap()
                .shift_remove("mfgUiConfigRel");
        }
        Ok(())
    }
}

fn write(
    tx: &mut Transaction,
    manifest: &mut Value,
    initial: &Snapshot,
    name: &str,
    data: &[u8],
) -> Result<Value> {
    let file = &initial.files[name];
    tx.write_tracked(
        manifest,
        file,
        data,
        &json!({"kind":"config","expectedBefore":initial.hashes[name]}),
    )?;
    let hash = components::hash(data);
    tx.assert_file_state(file, &json!(hash))?;
    tx.wuwa_outputs.insert(key(file), Some(hash.clone()));
    Ok(json!(hash))
}

fn remove(
    tx: &mut Transaction,
    manifest: &mut Value,
    initial: &Snapshot,
    name: &str,
) -> Result<()> {
    let file = &initial.files[name];
    let before = &initial.hashes[name];
    let rel = tx.track_before_write(
        manifest,
        file,
        &json!({"kind":"config","expectedBefore":before}),
        None,
    )?;
    manifest["added"]
        .as_array_mut()
        .context("errBackupInvalid")?
        .retain(|v| !tx.safe(text(v)).is_ok_and(|p| key(&p) == key(file)));
    tx.guarded_remove(file, before)?;
    set_installed_hash(manifest, &rel, None);
    tx.wuwa_outputs.insert(key(file), None);
    Ok(())
}
