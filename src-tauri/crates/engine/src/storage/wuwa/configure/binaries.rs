//! Pair updates of historical RTXManager files are authorized only when
//! both the original backups and the on-disk receipt still match.
use super::*;
use crate::{
    components::Library,
    hardware::enhanced::Layer,
    review::{Review, rejected},
    runtime,
    storage::engine_package::{self, Package},
};

fn choose_model(tx: &Transaction, initial: &Snapshot, config: &Value) -> Result<(Value, Value)> {
    if !enabled(&config["neuralMode"]) {
        return Ok((Value::Null, Value::Null));
    }
    let file = &initial.files[MODEL];
    let gpu = text(&config["gpuName"]);
    let expected = text(&config["neuralModelSha256"]);
    let id = models::normalize(
        config["neuralModelId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(if config["neuralMode"] == "legacy" {
                "310.8.0-RTX40"
            } else {
                "310.8.SF-v2"
            }),
    );
    let matches = |model: &Value| {
        models::matches(model, id) && (expected.is_empty() || model["sha256"] == expected)
    };
    let installed = if let Some(path) = tx.effective(file) {
        models::inspect(&path, true)
    } else {
        Value::Null
    };
    let chosen = if installed["valid"] == true && matches(&installed) {
        installed
    } else {
        models::list(
            config["payloadDir"].as_str().map(Path::new),
            config["userDataDir"].as_str().map(Path::new),
            gpu,
        )
        .map_err(|err| rejected(err.code, err.message))?
        .into_iter()
        .find(|v| v["availableOnDisk"] == true && matches(v))
        .unwrap_or_default()
    };
    let mut download = Value::Null;
    if chosen.is_null() {
        if id != "310.8.SF-v2" {
            download = models::action(
                "download",
                &json!({"id":id,"expectedSha256":expected,"gpuName":gpu}),
            )
            .map_err(|err| rejected(err.code, err.message))?;
            ensure!(
                !download.is_null(),
                fail("请先在模型库下载或导入所选神经渲染模型。")
            );
        }
    } else {
        let inspected = models::inspect(Path::new(text(&chosen["filePath"])), true);
        ensure!(
            inspected["valid"] == true && inspected["sha256"] == chosen["sha256"],
            fail("所选神经模型指纹已变化，请重新预览。")
        );
        let supported = models::compatibility(&inspected, gpu);
        ensure!(
            supported["compatible"] == true,
            fail(text(&supported["reason"]))
        );
    }
    Ok((chosen, download))
}
pub(super) struct Selection {
    package: Option<Package>,
    pub engine: Value,
    pub model: Value,
}
impl Selection {
    pub fn resolve(
        tx: &Transaction,
        initial: &Snapshot,
        config: &Value,
        installed: &Value,
        both_off: bool,
        manifest: &Value,
    ) -> Result<Self> {
        let (model, download) = choose_model(tx, initial, config)?;
        let retained = initial.owners.hash.is_some() && config.get("mfgPackageId").is_none();
        let id = text(&config["mfgPackageId"]);
        if !both_off {
            let library = Library::new(
                Path::new(text(&config["userDataDir"])),
                Path::new(text(&config["resources"])),
            );
            runtime::Cache::new(&library).require(&json!({"kind":"enhanced","route":"wuwa-proxy","config":config,"reuseProxy":retained||!id.is_empty(),"customModel":!model.is_null(),"modelDownload":download}))?;
        }
        ensure!(
            !enabled(&config["neuralMode"]) || !model.is_null(),
            fail("所选神经渲染模型尚未就绪。")
        );
        let package = if both_off || retained {
            None
        } else {
            Some(engine_package::resolve(config, "mfg-universal", id)?)
        };
        let engine = package
            .as_ref()
            .map_or_else(|| installed.clone(), |p| p.meta.clone());
        if !model.is_null()
            && initial.index.is_none()
            && key(Path::new(text(&model["filePath"]))) != key(&initial.files[MODEL])
            && !initial.hashes[MODEL].is_null()
            && !tracked(tx, manifest, &initial.files[MODEL])
            && !initial.owners.model.present
        {
            return Err(fail(
                "当前渠道没有官方资源清单，无法确认现有神经模型的归属；已保留 nvngx_dlssnr.dll，请先在原工具中还原。",
            ));
        }
        Ok(Self {
            package,
            engine,
            model,
        })
    }

    pub fn install(
        &self,
        tx: &mut Transaction,
        initial: &Snapshot,
        manifest: &mut Value,
    ) -> Result<()> {
        if tracked(tx, manifest, &initial.files[MODEL])
            && manifest["wuwaModelHash"].is_null()
            && manifest["neuralRendering"]["sha256"].is_string()
        {
            manifest["wuwaModelHash"] = manifest["neuralRendering"]["sha256"].clone();
        }
        if let Some(package) = &self.package
            && package.meta["sha256"] != initial.hashes[PROXY]
        {
            ensure!(
                engine_package::checked(&package.binary, &package.meta),
                fail("独立加载器缺失或指纹不匹配，请重新准备 MFG Unlocker 组件。")
            );
            let next = &package.meta["sha256"];
            update_receipt(tx, initial, manifest, PROXY, next)?;
            tx.copy_tracked(
                manifest,
                &package.binary,
                &initial.files[PROXY],
                &json!({"kind":"proxy","expectedBefore":initial.hashes[PROXY],"fixedSource":true}),
            )?;
            tx.assert_file_state(&initial.files[PROXY], next)
                .map_err(|_| fail("写入的独立加载器指纹与预览不一致。"))?;
            if let Some(notice) = &package.notice
                && (initial.index.is_some()
                    || initial.hashes[LICENSE].is_null()
                    || tracked(tx, manifest, &initial.files[LICENSE]))
            {
                tx.copy_tracked(
                    manifest,
                    notice,
                    &initial.files[LICENSE],
                    &json!({"kind":"license","expectedBefore":initial.hashes[LICENSE]}),
                )?;
            }
        }
        let source = Path::new(text(&self.model["filePath"]));
        if !self.model.is_null() && key(source) != key(&initial.files[MODEL]) {
            let next = &self.model["sha256"];
            update_receipt(tx, initial, manifest, MODEL, next)?;
            tx.copy_tracked(manifest,source,&initial.files[MODEL],&json!({"kind":"runtime","newVersion":self.model["version"],"expectedBefore":initial.hashes[MODEL],"fixedSource":true}))?;
            tx.assert_file_state(&initial.files[MODEL], next)
                .map_err(|_| fail("写入的神经模型指纹与预览不一致。"))?;
            manifest["wuwaModelHash"] = next.clone();
        }
        if !self.engine.is_null() {
            manifest["mfgLoader"] = json!({"version":self.engine["version"],"packageId":self.engine["packageId"],"sha256":self.engine["sha256"]});
        }
        Ok(())
    }
}

fn update_receipt(
    tx: &mut Transaction,
    initial: &Snapshot,
    manifest: &mut Value,
    kind: &str,
    next: &Value,
) -> Result<()> {
    let (receipt, name, swap, field, label) = if kind == PROXY {
        (
            &initial.owners.engine,
            ENGINE_RECEIPT,
            "rtxProxySwap",
            "proxyAfter",
            "加载器",
        )
    } else {
        (
            &initial.owners.model,
            MODEL_RECEIPT,
            "rtxModelSwap",
            "modelAfter",
            "模型",
        )
    };
    if !receipt.present && manifest[swap].is_null() {
        return Ok(());
    }
    let before = &initial.hashes[name];
    let prev = &manifest[swap];
    let file = &initial.files[name];
    ensure!(
        receipt.valid
            && prev[field] == initial.hashes[kind]
            && prev["receiptAfter"] == *before
            && *before == json!(receipt.hash),
        fail(format!(
            "RTXManager {label}或归属记录已变化，请刷新游戏配置后再应用。"
        ))
    );
    // The full ownership proof was established in Snapshot::authorize.
    if next == &initial.hashes[kind] {
        return Ok(());
    }
    ensure!(
        initial
            .index
            .as_ref()
            .is_none_or(|map| !map.contains_key(&key(file))),
        fail(format!("{label}归属记录被鸣潮标记为官方资源。"))
    );
    let mut record = receipt.record.clone();
    if kind == PROXY {
        record["hashes"][PROXY] = next.clone();
    } else {
        record["previous"] = record["installed"].clone();
        record["installed"] = next.clone();
    }
    let bytes = serde_json::to_vec_pretty(&record)?;
    tx.write_tracked(
        manifest,
        file,
        &bytes,
        &json!({"kind":"config","expectedBefore":before}),
    )?;
    let hash = components::hash(&bytes);
    tx.assert_file_state(file, &json!(hash))?;
    manifest[swap][field] = next.clone();
    manifest[swap]["receiptAfter"] = json!(hash);
    tx.wuwa_outputs.insert(key(file), Some(hash));
    tx.wuwa_outputs
        .insert(key(&initial.files[kind]), Some(text(next).to_owned()));
    Ok(())
}

pub(super) fn release(
    tx: &mut Transaction,
    initial: &Snapshot,
    manifest: &mut Value,
    profile: &Path,
    keep_loader: bool,
) -> Result<()> {
    let model = &initial.files[MODEL];
    let proxy = &initial.files[PROXY];
    let mut hashes = HashMap::new();
    hashes.insert(
        key(model),
        manifest["rtxModelSwap"]
            .get("modelAfter")
            .unwrap_or(&manifest["wuwaModelHash"])
            .clone(),
    );
    if !keep_loader {
        hashes.insert(
            key(proxy),
            manifest["rtxProxySwap"]
                .get("proxyAfter")
                .unwrap_or(&manifest["mfgLoader"]["sha256"])
                .clone(),
        );
    }
    for (enabled, swap, name) in [
        (true, "rtxModelSwap", MODEL_RECEIPT),
        (!keep_loader, "rtxProxySwap", ENGINE_RECEIPT),
    ] {
        if enabled && manifest[swap].is_object() {
            hashes.insert(
                key(&initial.files[name]),
                manifest[swap]["receiptAfter"].clone(),
            );
        }
    }
    let relevant = |v: &Value| {
        tx.safe(text(v))
            .is_ok_and(|path| hashes.contains_key(&key(&path)))
    };
    let mut subset = manifest.clone();
    if keep_loader {
        subset["rtxProxySwap"] = Value::Null;
    }
    for field in [
        "wuwaDiagnosticsHash",
        "wuwaModControlHash",
        "wuwaModControlEdited",
        "wuwaModUiEdited",
    ] {
        subset.as_object_mut().unwrap().shift_remove(field);
    }
    subset["added"]
        .as_array_mut()
        .context("errBackupInvalid")?
        .retain(relevant);
    subset["replaced"]
        .as_array_mut()
        .context("errBackupInvalid")?
        .retain(|v| relevant(&v["rel"]));
    let allowed = prepare_restore(tx, &subset, false)?;
    let missing = rows(&subset["added"])
        .iter()
        .filter_map(|v| {
            tx.safe(text(v))
                .ok()
                .filter(|p| !tx.exists(p))
                .map(|p| key(&p))
        })
        .collect::<HashSet<_>>();
    manifest["added"]
        .as_array_mut()
        .context("errBackupInvalid")?
        .retain(|v| !tx.safe(text(v)).is_ok_and(|p| missing.contains(&key(&p))));
    for (rel, replaced) in rows(&allowed["added"])
        .iter()
        .map(|v| (text(v), false))
        .chain(
            rows(&allowed["replaced"])
                .iter()
                .map(|v| (text(&v["rel"]), true)),
        )
    {
        let path = key(&tx.safe(rel)?);
        if !replaced && missing.contains(&path) {
            continue;
        }
        let mut installed = hashes.get(&path).cloned().unwrap_or_default();
        if installed.is_null() && path == key(model) && !profile.as_os_str().is_empty() {
            let record = Review::new(profile).read(tx.root())?;
            if let Some((_, entry)) = record["receipts"]
                .as_object()
                .into_iter()
                .flatten()
                .find(|(name, _)| tx.safe(name).is_ok_and(|p| key(&p) == path))
            {
                installed = entry["sha256"].clone();
            }
        }
        ensure!(
            journal::valid_hash(&installed),
            fail(format!("无法验证独立加载组件的安装指纹，请核对文件：{rel}"))
        );
        let original = if replaced {
            json!(tx.digest(&original_path(tx.root(), manifest, rel)?)?)
        } else {
            Value::Null
        };
        Layer::Mfg.release(
            tx,
            manifest,
            &mut json!({(rel):{"installed":installed,"original":original}}),
            rel,
        )?;
    }
    for (enabled, path, fields) in [
        (true, model, ["rtxModelSwap", "wuwaModelHash"]),
        (!keep_loader, proxy, ["rtxProxySwap", "mfgLoader"]),
    ] {
        if enabled && !tracked(tx, manifest, path) {
            for field in fields {
                manifest.as_object_mut().unwrap().shift_remove(field);
            }
        }
    }
    Ok(())
}
