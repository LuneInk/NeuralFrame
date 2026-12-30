//! Resolve package IDs against trusted manifests. An installed engine can
//! remain in place only while both its receipt and on-disk bytes are valid.
use super::*;
use crate::{
    runtime,
    storage::engine_package::{self, checked},
};

pub(super) const NOTICE: &str = "RTX-Encore-NOTICES.md";
pub(super) const LEGACY_NOTICE: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../assets/licenses/RTX-Encore-2.3-2.4-NOTICES.md"
));
pub(super) const FG: [&str; 6] = [
    "nvngx_dlssg.dll",
    "sl.interposer.dll",
    "sl.common.dll",
    "sl.dlss_g.dll",
    "sl.reflex.dll",
    "sl.pcl.dll",
];
const NOTICES: [(&str, &str); 3] = [
    (
        "THIRD_PARTY_NOTICES.md",
        "NeuralFrame-Streamline-NOTICES.md",
    ),
    ("nvngx_dlss.license.txt", "NeuralFrame-NVIDIA-LICENSE.txt"),
    ("reflex.license.txt", "NeuralFrame-Reflex-LICENSE.txt"),
];
pub(super) fn optional() -> impl Iterator<Item = &'static str> {
    FG.into_iter()
        .chain(NOTICES.map(|v| v.1))
        .chain(["nvngx_dlss.dll", "nvngx_dlssnr.dll"])
}
fn spec(pack: &str, name: &str) -> Result<&'static Value> {
    engine_package::member(pack, name)
        .ok_or_else(|| fail(format!("Encore 配套清单缺少文件：{name}")))
}
pub fn existing_sr(tx: &Transaction, exe: &Path) -> Result<Option<PathBuf>> {
    let dest = child(exe.parent().ok_or(JournalError::Unsafe)?, "nvngx_dlss.dll")?;
    let pin = spec("sr-modern", "nvngx_dlss.dll")?;
    Ok(tx
        .effective(&dest)
        .is_some_and(|f| checked(&f, pin))
        .then_some(dest))
}
fn missing() -> anyhow::Error {
    runtime::Missing::new(vec!["runtime:encore".into()], vec![]).into()
}

pub(super) struct Item {
    pub source: Option<PathBuf>,
    pub name: String,
    pub digest: String,
    pub reused: bool,
}
impl Item {
    fn new(file: Option<PathBuf>, name: &str, digest: &Value) -> Self {
        Self {
            source: file,
            name: name.into(),
            digest: text(digest).to_owned(),
            reused: false,
        }
    }
    fn catalog(payload: &Path, pack: &str, name: &str, dest: &str) -> Result<Self> {
        let item = spec(pack, name)?;
        let file = child(payload, text(&item["path"]))?;
        ensure!(
            checked(&file, item),
            fail(format!(
                "Encore 配套组件缺失或指纹不匹配，请重新准备：{name}"
            ))
        );
        Ok(Self::new(Some(file), dest, &item["sha256"]))
    }
}

pub(super) struct Engine {
    pub meta: Value,
    pub binary: Option<PathBuf>,
    notice: Option<PathBuf>,
}
impl Engine {
    pub fn resolve(
        options: &Value,
        prior: Option<&(Value, PathBuf)>,
        retain: bool,
    ) -> Result<Self> {
        if retain {
            let Some((meta, _)) = prior
                .filter(|(m, p)| m["verified"] == true && m["compatible"] == true && checked(p, m))
            else {
                return Err(fail(
                    "无法保留当前 Encore 加载器，请在游戏页明确选择推荐版本或已入库版本后重新预览。",
                ));
            };
            return Ok(Self {
                meta: meta.clone(),
                binary: None,
                notice: None,
            });
        }
        let package =
            engine_package::resolve(options, "encore", text(&options["encorePackageId"]))?;
        Ok(Self {
            meta: package.meta,
            binary: Some(package.binary),
            notice: package.notice,
        })
    }
    pub fn items(
        &self,
        tx: &Transaction,
        options: &Value,
        proxy: &str,
        selected: &[&str],
        keep_notice: bool,
    ) -> Result<Vec<Item>> {
        let payload = Path::new(text(&options["payloadDir"]));
        let exe = Path::new(text(&options["exePath"]));
        let mut files = Vec::new();
        if let Some(binary) = &self.binary {
            files.push(Item::new(Some(binary.clone()), proxy, &self.meta["sha256"]));
        }
        if selected.contains(&"fg") {
            for name in FG {
                files.push(Item::catalog(
                    payload,
                    if name.starts_with("nvngx") {
                        "fg-modern"
                    } else {
                        "sl-modern"
                    },
                    name,
                    name,
                )?);
            }
            for (name, dest) in NOTICES {
                files.push(Item::catalog(payload, "sl-modern", name, dest)?);
            }
        }
        if let Some(file) = &self.notice {
            files.push(Item::new(Some(file.clone()), NOTICE, &json!(sha256(file)?)));
        } else if self.binary.is_some() || !keep_notice {
            if self.meta["verified"] == true && self.meta["notice"].is_null() {
                let expected = &components::engines()["encore"]["notice"];
                ensure!(
                    expected["sha256"] == components::hash(LEGACY_NOTICE),
                    missing()
                );
                files.push(Item::new(None, NOTICE, &expected["sha256"]));
            } else {
                files.push(
                    Item::catalog(payload, "encore", "THIRD-PARTY-NOTICES.md", NOTICE)
                        .map_err(|_| missing())?,
                );
            }
        }
        if selected.contains(&"sr") {
            let name = "nvngx_dlss.dll";
            if let Some(dest) = existing_sr(tx, exe)? {
                files.push(Item::new(
                    Some(dest),
                    name,
                    &spec("sr-modern", name)?["sha256"],
                ));
            } else {
                files.push(Item::catalog(payload, "sr-modern", name, name)?);
            }
        }
        if selected.contains(&"nr") {
            let model = &options["model"];
            let source = Path::new(text(&model["filePath"]));
            ensure!(
                tx.effective(source)
                    .is_some_and(|p| receipt(&p, &model["sha256"])),
                fail("Encore 神经模型未就绪或文件已变化，请重新预览。")
            );
            assert_model_version(text(&model["version"]))?;
            files.push(Item::new(
                Some(source.to_owned()),
                "nvngx_dlssnr.dll",
                &model["sha256"],
            ));
        }
        Ok(files)
    }
}
