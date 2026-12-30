//! MFG 1.8 moves its control files to a subdirectory. Keep the original
//! location and bytes across upgrades, downgrades and later player edits.
use super::*;
use crate::{
    hardware::enhanced::control::{self, CONTROL, MOD_CONTROL, MOD_UI, UI},
    storage::transaction::set_installed_hash,
};

pub(super) struct Plan {
    pub receipt: Value,
    control: Change,
    menu: Option<Change>,
}
struct Change {
    origin: PathBuf,
    dest: PathBuf,
    bytes: Vec<u8>,
    before: Value,
    backup: bool,
}
impl Change {
    fn commit(self, tx: &mut Transaction, manifest: &mut Value) -> Result<()> {
        let migrating = self.origin != self.dest;
        let installed = json!(components::hash(&self.bytes));
        let before = if migrating {
            &Value::Null
        } else {
            &self.before
        };
        tx.assert_file_state(&self.origin, &self.before)?;
        if migrating || installed != self.before {
            tx.write_tracked(
                manifest,
                &self.dest,
                &self.bytes,
                &json!({"kind":"config","expectedBefore":before}),
            )?;
        }
        tx.assert_file_state(&self.dest, &installed)?;
        if migrating {
            let rel = tx.relative(&self.origin)?;
            if self.backup
                || ownership::added(manifest, &rel)
                || ownership::replaced(manifest, &rel).is_some()
            {
                tx.track_before_write(
                    manifest,
                    &self.origin,
                    &json!({"kind":"config","expectedBefore":self.before}),
                    None,
                )?;
                if let Some(added) = manifest["added"].as_array_mut() {
                    added.retain(|v| !same(string(v), &rel));
                }
            }
            tx.guarded_remove(&self.origin, &self.before)?;
            set_installed_hash(manifest, &rel, None);
        }
        Ok(())
    }
}
impl Plan {
    pub(super) fn commit(self, tx: &mut Transaction, manifest: &mut Value) -> Result<()> {
        let other = if self.receipt["controlRel"] == MOD_CONTROL {
            CONTROL
        } else {
            MOD_CONTROL
        };
        let exe = tx.safe(string(&manifest["game"]["exe"]))?;
        let path = tx.safe(&tx.relative(&exe.with_file_name(other))?)?;
        self.control.commit(tx, manifest)?;
        tx.assert_file_state(&path, &Value::Null)?;
        if let Some(change) = self.menu {
            change.commit(tx, manifest)?;
        }
        Ok(())
    }
}

struct Fields {
    values: Value,
    changes: Value,
}
impl Fields {
    fn set(&mut self, key: &str, value: Option<Value>) {
        if self.values.get(key) == value.as_ref() {
            return;
        }
        let saved = &self.changes[key];
        let mut change = if saved.is_object() && self.values.get(key) == saved.get("value") {
            saved.clone()
        } else if let Some(v) = self.values.get(key) {
            json!({"before":v})
        } else {
            json!({})
        };
        if let Some(v) = value {
            self.values[key] = v.clone();
            change["value"] = v;
        } else {
            remove(&mut self.values, key);
            remove(&mut change, "value");
        }
        self.changes[key] = change;
    }
    fn apply(
        &mut self,
        graphics: &Value,
        vendor: &str,
        initial: bool,
        starting: bool,
        write_off: bool,
    ) -> Result<()> {
        let scene = !vendor.is_empty();
        if starting {
            if scene {
                ensure!(
                    self.values["dlss5"] != true,
                    "现有配置已开启神经渲染，请先在原配置中关闭。"
                );
            } else {
                ensure!(
                    self.values["dlss5"] != true
                        && (self.values["followGame"] == true
                            || self.values["mode"] != "dynamic"
                                && self.values["multiplier"].as_f64().unwrap_or_default() <= 1.0),
                    "现有配置已开启 NVIDIA 帧生成或神经渲染，请先在原配置中关闭。"
                );
            }
        }
        let count = graphics.get("multiplier");
        if vendor == "nvidia" {
            if let Some(multiplier) = count {
                self.set("followGame", Some(false.into()));
                self.set("mode", Some("fixed".into()));
                self.set("multiplier", Some(multiplier.clone()));
            }
            ensure!(
                !initial || self.values["xemfgStandalone"] != 1,
                "现有配置已开启 XeMFG 独立模式，请先在原配置中关闭或选择 AMD/Intel XeMFG 路线。"
            );
        } else {
            if initial || count.is_some() {
                let frames = count
                    .cloned()
                    .or_else(|| {
                        self.values
                            .get("xemfgFrames")
                            .filter(|v| scene && valid_frames(v))
                            .cloned()
                    })
                    .unwrap_or(2.into());
                self.set("xemfgStandalone", Some(1.into()));
                self.set("xemfgFrames", Some(frames));
                self.set("xemfgDynamic", Some(0.into()));
            } else if !scene && !write_off && self.values["xemfgFrames"] == 1 {
                self.set("xemfgStandalone", Some(0.into()));
                let prior = &self.changes["xemfgFrames"]["before"];
                self.set("xemfgFrames", valid_frames(prior).then(|| prior.clone()));
            }
            if !scene && let Some(mode) = graphics.get("xeMode") {
                self.set(
                    "xemfgStreamline",
                    (mode == "compatibility").then_some(2.into()),
                );
            }
        }
        control::validate(&self.values, write_off, CONTROL)
    }
}
pub(super) fn valid_frames(value: &Value) -> bool {
    value
        .as_f64()
        .is_some_and(|v| v.fract() == 0.0 && (2.0..=6.0).contains(&v))
}

impl Install<'_> {
    fn ui_plan(&self, subfolder: bool, was_subfolder: bool) -> Result<(Value, Option<Change>)> {
        let previous = &self.previous["uiControl"];
        if !subfolder && !was_subfolder {
            return Ok((previous.clone(), None));
        }
        let root = self.local(UI)?;
        let nested = self.local(MOD_UI)?;
        let root_exists = self.tx.exists(&root);
        let nested_exists = self.tx.exists(&nested);
        ensure!(
            !root_exists || !nested_exists,
            "同时检测到 {UI} 与 {MOD_UI}，无法安全合并或覆盖；请先保留需要的一份并移走另一份。"
        );
        if !root_exists && !nested_exists {
            let receipt = if subfolder && !previous.is_object() {
                json!({"origin":"none","originRel":null,"originSha":null,"rel":null,"installed":null,"edited":false})
            } else {
                previous.clone()
            };
            return Ok((receipt, None));
        }
        if !subfolder && root_exists && !previous.is_object() {
            return Ok((Value::Null, None));
        }
        let (origin, from) = if root_exists {
            (&root, "root")
        } else {
            (&nested, "mod")
        };
        let (dest, rel) = if subfolder {
            (&nested, MOD_UI)
        } else {
            (&root, UI)
        };
        ensure!(self.tx.is_file(origin), "UI 配置文件不是普通文件。");
        ensure!(
            self.tx
                .effective(origin)
                .is_none_or(|p| p.metadata().is_ok_and(|m| m.len() <= 65536)),
            "UI 配置文件超出 64 KiB 限制。"
        );
        let bytes = self.tx.read(origin)?;
        ensure!(bytes.len() <= 65536, "UI 配置文件超出 64 KiB 限制。");
        ensure!(
            !bytes.starts_with(&[0xff, 0xfe]) || bytes.len().is_multiple_of(2),
            "UI 配置文件的 UTF-16 数据不完整。"
        );
        ensure!(
            !ini::decode(&bytes).contains('\0'),
            "UI 配置文件包含无效的空字节。"
        );
        let sha = json!(components::hash(&bytes));
        let mut receipt = if previous.is_object() {
            previous.clone()
        } else if subfolder {
            json!({"origin":from,"originRel":if root_exists{UI}else{MOD_UI},"originSha":sha})
        } else {
            json!({"origin":"none","originRel":null,"originSha":null})
        };
        receipt["edited"] = (receipt["edited"] == true
            || receipt["origin"] == "none"
            || ["installed", "originSha"]
                .iter()
                .any(|&key| receipt[key].is_string() && receipt[key] != sha))
        .into();
        receipt["rel"] = rel.into();
        receipt["installed"] = sha.clone();
        let change = (origin != dest).then(|| Change {
            origin: origin.clone(),
            dest: dest.clone(),
            before: sha,
            bytes,
            backup: receipt["origin"] == from,
        });
        Ok((receipt, change))
    }
    fn control_origin(&self, source: &str, active: &str, created: bool) -> Result<Value> {
        if created {
            return Ok(Value::Null);
        }
        let saved = &self.previous["control"];
        if !saved.is_object() {
            return Ok(source.into());
        }
        if let Some(origin) = saved.get("originRel") {
            ensure!(
                origin.is_null() || matches!(string(origin), CONTROL | MOD_CONTROL),
                "无法确认原始 MFG 配置位置，已停止还原并保留现有文件。"
            );
            return Ok(origin.clone());
        }
        for name in [
            active,
            if active == MOD_CONTROL {
                CONTROL
            } else {
                MOD_CONTROL
            },
        ] {
            let rel = self.tx.relative(&self.local(name)?)?;
            if ownership::replaced(self.manifest, &rel).is_some() {
                return Ok(name.into());
            }
        }
        Ok(source.into())
    }
    pub(super) fn migration(&self, selected: &Value, vendor: &str) -> Result<Plan> {
        let scene = !vendor.is_empty();
        let proxy = self.local("version.dll")?;
        let previous = &self.previous;
        let saved = &previous["control"];
        let subfolder = selected["capabilities"]["modFolder"] == true;
        let (name, other) = if subfolder {
            (MOD_CONTROL, CONTROL)
        } else {
            (CONTROL, MOD_CONTROL)
        };
        let dest = self.local(name)?;
        let origin = self.local(other)?;
        let migrating = self.tx.exists(&origin);
        ensure!(
            !migrating || !self.tx.exists(&dest),
            "同时检测到 {CONTROL} 与 {MOD_CONTROL}，无法安全合并或覆盖；请先保留需要的一份并移走另一份。"
        );
        let (source, origin) = if migrating {
            (other, origin)
        } else {
            (name, dest.clone())
        };
        let previous_name = previous["controlRel"].as_str().unwrap_or(CONTROL);
        let sha = previous
            .get("providerSha256")
            .unwrap_or(&previous["files"][self.tx.relative(&proxy)?]);
        let old_engine = if scene {
            selected.clone()
        } else {
            by_version(&previous["version"], sha, Some(self.profile))
        };
        let was_subfolder = previous.is_object()
            && (previous_name == MOD_CONTROL || old_engine["capabilities"]["modFolder"] == true);
        let write_off = selected["capabilities"]["xemfgOffFrame"] == true;
        let read_off = write_off
            || !scene
                && (old_engine["capabilities"]["xemfgOffFrame"] == true
                    || previous_name == MOD_CONTROL
                    || source == MOD_CONTROL);
        let present = self.tx.exists(&origin);
        let (current, before, bytes) = if present {
            ensure!(
                self.tx.is_file(&origin)
                    && self
                        .tx
                        .effective(&origin)
                        .is_none_or(|p| p.metadata().is_ok_and(|m| m.len() <= 4096)),
                "{CONTROL} 超出上游配置格式或 4096 字节限制。"
            );
            let bytes = self.tx.read(&origin)?;
            (
                control::parse(&bytes, CONTROL)?,
                json!(components::hash(&bytes)),
                bytes,
            )
        } else {
            (json!({}), Value::Null, Vec::new())
        };
        let mut fields = Fields {
            values: current.clone(),
            changes: obj(&saved["fields"]),
        };
        if !present {
            fields.set("followGame", Some(true.into()));
            fields.set("mode", Some("follow".into()));
            fields.set("multiplier", Some(1.into()));
        }
        control::validate(&fields.values, read_off, CONTROL)?;
        fields.apply(
            self.graphics,
            vendor,
            !present || !saved.is_object(),
            !self.tx.exists(&proxy),
            write_off,
        )?;
        let bytes = if current == fields.values {
            bytes
        } else {
            control::serialize(&fields.values, CONTROL)?
        };
        let created = saved["created"].as_bool().unwrap_or(!present);
        let edited = saved["edited"] == true || saved.is_object() && saved["installed"] != before;
        let origin_rel = self.control_origin(
            source,
            previous["controlRel"].as_str().unwrap_or(name),
            created,
        )?;
        let mut receipt = json!({"controlRel":name,"settings":[self.tx.relative(&dest)?],"control":{
            "fields":fields.changes,"created":created,"edited":edited,"installed":components::hash(&bytes),"originRel":origin_rel}});
        let mut locations = items(&previous["migratedFrom"])
            .iter()
            .filter(|v| scene || *v != name)
            .cloned()
            .collect::<Vec<_>>();
        if migrating && !locations.iter().any(|v| *v == other) {
            locations.push(other.into());
        }
        if !locations.is_empty() {
            receipt["migratedFrom"] = locations.into();
        }
        let (ui, menu) = self.ui_plan(subfolder, was_subfolder)?;
        if ui.is_object() {
            receipt["uiControl"] = ui;
        }
        Ok(Plan {
            receipt,
            control: Change {
                origin,
                dest,
                before,
                bytes,
                backup: true,
            },
            menu,
        })
    }
}
