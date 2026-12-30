//! Pin the main DLL and its optional companions to a single verified release.
//! Recheck the selected files after validating the library catalogue.
use super::*;
use crate::{components::patches::Index, pe::Pe, scan::find_markers};

pub(super) struct Engine {
    pub metadata: Value,
    pub file: PathBuf,
    pub notice: Option<PathBuf>,
    pub companions: Vec<(String, PathBuf, Value)>,
}
pub(super) struct Intel {
    pub directory: PathBuf,
    pub files: Value,
    pub version: Value,
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn entry<'a>(pkg: &'a Value, name: &str) -> Option<&'a str> {
    items(&pkg["files"])
        .iter()
        .filter_map(|v| v["rel"].as_str())
        .find(|rel| rel.replace('\\', "/").eq_ignore_ascii_case(name))
}

impl Install<'_> {
    fn library(&self) -> components::Library {
        components::Library::new(
            self.profile,
            file(&self.options["resources"]).unwrap_or(self.profile),
        )
    }
    pub(super) fn package_id(&self, key: &str) -> String {
        let selected = self
            .graphics
            .get(key)
            .filter(|v| !v.is_null() || (self.route == "mfg-scene-feed" && key == "mfgPackageId"));
        string(selected.unwrap_or(&self.previous[key])).to_owned()
    }
    pub(super) fn intel(&self, id: &str) -> Result<Option<Intel>> {
        if id.is_empty() {
            return Ok(None);
        }
        ensure!(
            !self.profile.as_os_str().is_empty() && valid_id(id),
            "请选择已核验的 Intel XeSS 帧生成与 XeLL 组合。"
        );
        let library = self.library();
        let pkg = library.package(id)?;
        ensure!(
            pkg["component"] == pack(INTEL)["component"]
                && components::compatibility(&pkg, &Index::read(self.profile))["gameSelectable"]
                    == true,
            "请选择已核验的 Intel XeSS 帧生成与 XeLL 组合。"
        );
        library.verify(&pkg)?;
        let mut files = json!({});
        for row in items(&pkg["files"]) {
            files[string(&row["rel"])] = json!({"sha256":row["sha256"],"size":row["size"]});
        }
        Ok(Some(Intel {
            directory: library.directory(&pkg)?,
            files,
            version: pkg["version"].clone(),
        }))
    }
    pub(super) fn engine(&self, id: &str, streamline: bool) -> Result<Option<Engine>> {
        let scene = self.route == "mfg-scene-feed";
        if scene {
            ensure!(
                valid_id(id),
                "MFG 场景输入需要明确选择已核验并入库的 MFG Unlocker 1.8.x 组件包。"
            );
            ensure!(
                !self.profile.as_os_str().is_empty(),
                "无法读取组件库以核验 MFG Unlocker 1.8.x 组件包。"
            );
        } else if id.is_empty() {
            return Ok(None);
        }
        ensure!(!self.profile.as_os_str().is_empty(), "无法读取引擎组件库");
        let library = self.library();
        let pkg = match library.package(id) {
            Ok(pkg) => pkg,
            Err(_) if scene => bail!("所选 MFG Unlocker 1.8.x 组件包不存在或已移除，请重新选择。"),
            Err(e) => return Err(e),
        };
        ensure!(
            pkg["component"] == MOD,
            "{}",
            if scene {
                "所选组件不是 MFG Unlocker 组件包。"
            } else {
                "所选包与目标组件不匹配，请重新选择。"
            }
        );
        let metadata = components::describe_with_index(MOD, &pkg, &Index::read(self.profile));
        if metadata["streamlineMismatch"] == true || !scene && metadata["noticeMismatch"] == true {
            bail!("{}", string(&metadata["reason"]));
        }
        let caps = &metadata["capabilities"];
        if scene {
            ensure!(
                metadata["compatible"] == true
                    && caps["sceneFeed"] == true
                    && caps["modFolder"] == true,
                "所选引擎版本不支持无 DLSS 场景输入；请明确选择已核验的 MFG Unlocker 1.8.x 完整发布包。"
            );
        } else {
            ensure!(
                metadata["compatible"] == true,
                "所选引擎版本未验证，请选择推荐版本或其他已验证版本。"
            );
        }
        library.verify(&pkg)?;
        let directory = library.directory(&pkg)?;
        let rel = entry(&pkg, "MFGUnlocker.dll").ok_or_else(|| {
            anyhow::anyhow!(if scene {
                "所选组件包缺少 MFGUnlocker.dll。"
            } else {
                "引擎组件路径不正确"
            })
        })?;
        let file = components::safe(&directory, rel)?;
        ensure!(
            matches(&file, &metadata),
            "{}",
            if scene {
                "组件库中的 MFGUnlocker.dll 已变化或损坏，请重新导入。"
            } else {
                "引擎组件文件已变化，请重新下载：MFGUnlocker.dll"
            }
        );
        ensure!(
            Pe::open(&file)?.is_some_and(|pe| pe.bitness(scene, false) == Some(64))
                && !find_markers(&file, &["MFGUnlocker".to_owned()])?.is_empty(),
            "{}",
            if scene {
                "组件库中的 MFGUnlocker.dll 架构或标识不匹配。"
            } else {
                "引擎组件角色或架构不匹配：MFGUnlocker.dll"
            }
        );
        if !scene {
            ensure!(
                caps["xeMfgStreamline"] == true,
                "所选引擎版本不支持当前 XeMFG 路线。"
            );
        }
        let mut companions = Vec::new();
        if streamline {
            let expected = items(&metadata["streamlineFiles"]);
            ensure!(
                !expected.is_empty(),
                "所选 MFG Unlocker 版本未定义 RTXMFG-Streamline 配套清单。"
            );
            for spec in expected {
                let name = string(&spec["name"]);
                let version = string(&metadata["version"]);
                let rel=entry(&pkg,name).ok_or_else(||anyhow::anyhow!("所选 {version} 组件包缺少 {name}；请重新导入完整官方发布包 MFGUnlocker-v{version}.zip。"))?;
                let source = components::safe(&directory, rel)?;
                ensure!(
                    matches(&source, spec),
                    "所选 {version} 组件包中的 {name} 大小或指纹不匹配，已停止安装。"
                );
                if basename(name).eq_ignore_ascii_case("sl.interposer.dll") {
                    let exports =
                        ["slInit", "slShutdown", "slGetFeatureFunction"].map(str::to_owned);
                    ensure!(
                        Pe::open(&source)?
                            .is_some_and(|mut pe| pe.bitness(true, false) == Some(64)
                                && pe.has_exports(&exports, Some("sl.interposer.dll"))),
                        "所选组件包中的 sl.interposer.dll 不是有效的 64 位 Streamline interposer。"
                    );
                }
                companions.push((name.to_owned(), source, spec.clone()));
            }
        }
        let notice = items(&pkg["files"])
            .iter()
            .filter_map(|v| v["rel"].as_str())
            .find(|v| basename(v) == "MFG-Unlocker-LICENSE.txt")
            .map(|rel| components::safe(&directory, rel))
            .transpose()?;
        Ok(Some(Engine {
            metadata,
            file,
            notice,
            companions,
        }))
    }
}
