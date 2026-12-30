//! Capture the independent launcher index, NeuralFrame manifest, and all
//! adjacent bytes before consulting the package cache. Recheck at the
//! first write, and give each individual write its own expected hash.
use super::*;
use crate::storage::transaction::MANIFEST;

const EXTERNAL: &str =
    "RTXMFG-Universal.json 已被外部工具修改。已保留当前文件，请刷新游戏配置或先还原后再应用。";
const CHANGED: &str = "游戏文件或归属记录在准备期间已变化，请重新预览后再应用。";

pub(super) struct Snapshot {
    pub bin: PathBuf,
    pub owners: Ownership,
    pub links: ownership::Legacy,
    pub index: Option<HashMap<String, Value>>,
    pub hashes: HashMap<&'static str, Value>,
    pub files: HashMap<&'static str, PathBuf>,
}

fn current(tx: &Transaction, path: &Path, name: &str) -> Result<Value> {
    if !tx.exists(path) {
        return Ok(Value::Null);
    }
    ensure!(tx.is_file(path), fail(format!("加载器文件无效：{name}")));
    let limit = match name {
        CONTROL | MOD_CONTROL => 4096,
        UI | MOD_UI => 65536,
        _ => u64::MAX,
    };
    if limit != u64::MAX {
        let meta = tx
            .effective(path)
            .ok_or_else(|| fail(CHANGED))?
            .symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= limit,
            fail(format!("无法读取现有的独立加载器配置，已保留 {name}。"))
        );
    }
    Ok(json!(tx.digest(path)?))
}

impl Snapshot {
    pub fn capture(tx: &Transaction, root: &Path, manifest: &Value) -> Result<Self> {
        let bin = child(root, "Client/Binaries/Win64")?;
        let mut files =
            HashMap::from([(MANIFEST, tx.safe(MANIFEST)?), (INDEX, child(root, INDEX)?)]);
        for name in [
            PROXY,
            CONTROL,
            MOD_CONTROL,
            UI,
            MOD_UI,
            MODEL,
            LICENSE,
            ENGINE_RECEIPT,
            MODEL_RECEIPT,
        ] {
            let file = child(&bin, name)?;
            tx.relative(&file)?;
            files.insert(name, file);
        }
        let mut hashes = HashMap::new();
        for (&name, path) in &files {
            hashes.insert(name, current(tx, path, name)?);
        }
        // Ownership and the next manifest must describe the receipt whose
        // digest will guard the first write, even during a concurrent edit.
        ensure!(
            tx.active_manifest()?.as_ref().unwrap_or(&Value::Null) == manifest,
            fail(CHANGED)
        );
        let index = resources::resources(root)?;
        for name in [PROXY, CONTROL, MOD_CONTROL, MODEL, LICENSE, UI, MOD_UI] {
            ensure!(
                index
                    .as_ref()
                    .is_none_or(|map| !map.contains_key(&key(&files[name]))),
                fail(format!(
                    "加载位置属于鸣潮官方资源：{}",
                    name.rsplit('/').next().unwrap_or(name)
                ))
            );
        }
        let owners = Ownership::inspect(tx, &bin)?;
        let links = ownership::legacy(tx, manifest, &bin, &owners)?;
        ensure!(hashes[PROXY] == json!(owners.hash), fail(CHANGED));
        Ok(Self {
            bin,
            owners,
            links,
            index,
            hashes,
            files,
        })
    }

    pub fn authorize(&self, tx: &Transaction, manifest: &Value, config: &Value) -> Result<()> {
        let owners = &self.owners;
        let legacy = &self.links;
        let proxy = key(&self.files[PROXY]);
        let model = key(&self.files[MODEL]);
        let allowed = legacy.engine.linked || legacy.control_only;
        if owners.engine.present && !allowed {
            if legacy.control_valid
                && owners.engine.valid
                && manifest["rtxProxySwap"].is_null()
                && journal::valid_hash(&manifest["rtxControlHash"])
                && manifest["rtxControlHash"] != self.hashes[CONTROL]
            {
                return Err(fail(EXTERNAL));
            }
            return Err(preview::conflict(owners, &proxy, PROXY));
        }
        if owners.model.present && !legacy.model.linked {
            return Err(preview::conflict(owners, &model, MODEL));
        }
        if !owners.signed.is_empty() && !legacy.tracked && !legacy.control_only {
            return Err(preview::conflict(owners, &proxy, PROXY));
        }
        ensure!(
            manifest["rtxProxySwap"].is_null()
                || (owners.engine.present
                    && owners.engine.valid
                    && legacy.engine.linked
                    && legacy.engine.matches),
            fail("RTXManager 加载器或归属记录已变化，请刷新游戏配置后再应用。")
        );
        ensure!(
            manifest["rtxModelSwap"].is_null()
                || (owners.model.present
                    && owners.model.valid
                    && legacy.model.linked
                    && legacy.model.matches),
            fail("RTXManager 模型或归属记录已变化，请刷新游戏配置后再应用。")
        );
        if allowed || legacy.model.linked {
            if let Some(hash) = manifest.get("rtxControlHash") {
                ensure!(
                    journal::valid_hash(hash),
                    fail(
                        "RTXMFG-Universal.json 的归属摘要无效。已保留当前文件，请刷新游戏配置或先还原后再应用。"
                    )
                );
                ensure!(*hash == self.hashes[CONTROL], fail(EXTERNAL));
            } else if !self.hashes[CONTROL].is_null() {
                ensure!(
                    legacy.control_valid,
                    fail(
                        "RTXMFG-Universal.json 缺少归属摘要，历史安装也没有记录此文件。请先在原工具中还原后再应用。"
                    )
                );
                ensure!(
                    !owners.owns(&key(&self.files[CONTROL]), legacy.tracked),
                    fail(
                        "RTXMFG-Universal.json 缺少归属摘要，无法确认归属。已保留当前文件，请先还原后再应用。"
                    )
                );
            }
        }
        if legacy.control_only && !legacy.engine.linked {
            ensure!(
                config.get("mfgPackageId").is_none() && owners.hash.is_some(),
                fail(
                    "当前旧联动仅授权修改 RTXMFG-Universal.json，不允许替换加载器 version.dll 或修改归属记录。"
                )
            );
            ensure!(
                !enabled(&config["neuralMode"]) || legacy.model.linked,
                fail(
                    "当前旧联动仅授权修改 RTXMFG-Universal.json，不允许安装或接管神经渲染模型 nvngx_dlssnr.dll。"
                )
            );
            ensure!(
                config["mfgAdvanced"].get("diagnosticLogging").is_none(),
                fail(
                    "当前旧联动仅授权修改 RTXMFG-Universal.json，不允许修改诊断界面设置 RTX40MFG-UI.ini。"
                )
            );
        }
        let control = if self.hashes[CONTROL].is_null() {
            MOD_CONTROL
        } else {
            CONTROL
        };
        ensure!(
            self.index.is_some()
                || owners.hash.is_some()
                || self.hashes[control].is_null()
                || tracked(tx, manifest, &self.files[control]),
            fail(
                "当前渠道没有官方资源清单，且存在来源未确认的 RTXMFG 配置；已保留该文件，请先确认原加载器。"
            )
        );
        Ok(())
    }

    pub fn existing(&self, tx: &Transaction, root: &Path, manifest: &Value) -> Result<()> {
        for name in [
            "renodx-mfgunlock.addon64",
            "renodx-dlss5.addon64",
            "renodx-dlss.addon64",
            "OptiScaler/plugins/MFGUnlocker.asi",
        ] {
            ensure!(
                !tx.exists(&child(&self.bin, name)?),
                fail(format!(
                    "请先还原旧加载插件，再应用鸣潮独立加载配置：{name}"
                ))
            );
        }
        ensure!(
            !self.owners.engine.present || self.owners.engine.valid,
            fail("无法读取 RTXManager 加载器归属记录。已保留现有文件。")
        );
        ensure!(
            self.owners.hash.is_none()
                || manifest["mfgLoader"].is_null()
                || !tracked(tx, manifest, &self.files[PROXY])
                || manifest["mfgLoader"]["sha256"] == self.hashes[PROXY],
            fail("现有独立加载器已被其他工具修改，请先还原或重新确认归属。")
        );
        for item in self.index.iter().flat_map(|v| v.values()) {
            let name = text(&item["dest"]);
            if name.rsplit(['/', '\\']).next().is_some_and(|s| {
                s.eq_ignore_ascii_case("nvngx_dlssg.dll")
                    || s.eq_ignore_ascii_case("nvngx_dlss.dll")
            }) {
                ensure!(
                    resources::matches_resource(tx, &child(root, name)?, item)?,
                    fail(format!(
                        "鸣潮的原版 DLSS 文件已改变，请先还原旧补丁或用启动器修复：{name}"
                    ))
                );
            }
        }
        Ok(())
    }
    pub fn validate(&self, tx: &Transaction) -> Result<()> {
        for (&name, file) in &self.files {
            tx.assert_file_state(file, &self.hashes[name])
                .map_err(|_| fail(CHANGED))?;
        }
        Ok(())
    }
}
