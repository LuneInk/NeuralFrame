//! Existing OptiScaler hosts retain ownership of their own files and settings.
//! The first activation may enable FG. Reapply preserves the game's menu state.
use super::*;
use crate::library::inspection::hosts::Config;
use opti::{flag, input_settings};

impl Install<'_> {
    fn conflict_check(&self, config: &Config) -> Result<()> {
        for name in [
            "RTXMFG-Universal.json",
            "MFG-Unlocker/RTXMFG-Universal.json",
            "rtx-encore.jsonc",
            "dlssg_sm86.ini",
        ] {
            ensure!(
                !self.tx.exists(&self.local(name)?),
                "已有独立帧生成配置，请先还原原有帧生成路线。"
            );
        }
        if flag(config, "Plugins", "LoadAsiPlugins", false)? {
            ensure!(
                config.default_path("Plugins", "Path", self.bin, "OptiScaler/plugins")
                    && !self.tx.exists(&self.local(PLUGIN)?),
                "现有 ASI 帧生成插件或自定义加载目录与 OptiFG 冲突。"
            );
        }
        let mut addons = vec![];
        for name in [
            "renodx-dlss5.addon64",
            "renodx-dlss.addon64",
            "dlss5-feed.addon64",
            "renodx-mfgunlock.addon64",
        ] {
            if self.tx.exists(&self.local(name)?) {
                addons.push(name);
            }
        }
        if !addons.is_empty()
            && (flag(config, "Plugins", "LoadReshade", false)? || self.reshade()?.is_some())
        {
            let reshade = self.read(&self.local("ReShade.ini")?)?.text;
            ensure!(
                !addons
                    .into_iter()
                    .any(|name| ini::enable_addons(&reshade, &[name]) == reshade),
                "现有 ReShade 正在加载 NVIDIA 消费者或帧生成插件，请先关闭该插件。"
            );
        }
        Ok(())
    }
    pub(super) fn opti_fg(&mut self) -> Result<()> {
        let host = hosts::optifg_host(self.exe);
        let mut target = self.target.clone();
        target["optiFgHost"] = host.is_some().into();
        if let Some(reason) = routes::opti_fg_reason(&target) {
            bail!(reason);
        }
        ensure!(
            self.graphics.as_object().is_none_or(|map| map.is_empty()),
            "OptiFG 使用 FSR 帧生成输出，游戏内可调整其参数。"
        );
        let config_file = self.local("OptiScaler.ini")?;
        let config = Config::parse(&self.read(&config_file)?.text)
            .ok_or_else(|| anyhow::anyhow!("OptiScaler.ini 格式不正确。"))?;
        self.conflict_check(&config)?;
        let get = |section, key| {
            config
                .get(section, key)
                .unwrap_or("auto")
                .trim()
                .to_ascii_lowercase()
        };
        let input = get("FrameGen", "FGInput");
        let output = get("FrameGen", "FGOutput");
        ensure!(
            matches!(input.as_str(), "upscaler" | "auto" | "nofg")
                && matches!(output.as_str(), "fsrfg" | "auto" | "nofg"),
            "已有其他帧生成输入或输出，请先在 OptiScaler 菜单中关闭原路线。"
        );
        let sr = get("Upscalers", "Dx12Upscaler");
        ensure!(
            matches!(
                sr.as_str(),
                "auto" | "dlss" | "ffx" | "fsr21" | "fsr22" | "xess"
            ),
            "未识别当前 DirectX 12 超分后端，请先核对 OptiScaler 配置。"
        );
        let available = &target["optiFgInputs"];
        let mut changes = input_settings(&config, available)?;
        if flag(&config, "DlssNr", "Enabled", false)? {
            changes.push(("DlssNr", "Enabled", "false"));
        }
        if matches!(sr.as_str(), "auto" | "dlss") {
            changes.push(("Upscalers", "Dx12Upscaler", "ffx"));
        }
        if input != "upscaler" {
            changes.push(("FrameGen", "FGInput", "upscaler"));
        }
        if output != "fsrfg" {
            changes.push(("FrameGen", "FGOutput", "fsrfg"));
        }
        if !flag(&config, "FrameGen", "Enabled", false)? && !self.previous.is_object() {
            changes.push(("FrameGen", "Enabled", "true"));
        }
        let fields = changes
            .into_iter()
            .map(|(s, k, v)| field(s, k, v))
            .collect::<Vec<_>>();
        self.edit(&config_file, &[], &fields, true)?;
        self.manifest["graphicsRoute"] = json!({"providerVersion":host,"inputs":available});
        Ok(())
    }
    fn check_loaders(&self) -> Result<()> {
        for name in items(&HOSTS["xemfg"]["hostNames"])
            .iter()
            .filter_map(Value::as_str)
            .chain([
                "dinput8.dll",
                "d3d9.dll",
                "d3d10.dll",
                "d3d11.dll",
                "dsound.dll",
                "binkw64.dll",
                "bink2w64.dll",
                "xinput1_1.dll",
                "xinput1_2.dll",
                "xinput1_3.dll",
                "xinput1_4.dll",
                "xinput9_1_0.dll",
                "xinputuap.dll",
                "MFGUnlocker.asi",
                "RTXMFG.asi",
            ])
        {
            let Some(path) = self.tx.effective(&self.local(name)?) else {
                continue;
            };
            let version = Version::open(&path);
            ensure!(
                !["MFGUnlocker.dll", "MFG Unlocker", "RTXMFG.dll"]
                    .iter()
                    .any(|marker| version.mentions(marker)),
                "检测到已有 MFG 独立加载器，请先通过原管理工具恢复：{name}"
            );
        }
        let plugins = self.local("OptiScaler/plugins")?;
        if self.tx.exists(&plugins) {
            for path in self.tx.read_dir(&plugins)? {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if !name.to_lowercase().ends_with(".asi")
                    || name.eq_ignore_ascii_case("mfgunlocker.asi")
                {
                    continue;
                }
                let Some(path) = self
                    .tx
                    .effective(&self.local(&format!("OptiScaler/plugins/{name}"))?)
                else {
                    continue;
                };
                let version = Version::open(&path);
                ensure!(
                    !version.mentions("MFG Unlocker") && !version.mentions("RTXMFG.dll"),
                    "检测到重复的 MFG 插件：{name}"
                );
            }
        }
        Ok(())
    }
    fn upscaler_fields(&self, text: &str) -> Vec<Field> {
        let disabled = |key: &str| {
            ini::get(text, "Inputs", key).is_some_and(|s| s.eq_ignore_ascii_case("false"))
        };
        let dlss = &["EnableDlssInputs"][..];
        let xess = &["EnableXeSSInputs"][..];
        let fidelity = &["EnableFfxInputs", "UseFfxInputs"][..];
        if !dlss
            .iter()
            .chain(xess)
            .chain(fidelity)
            .any(|key| disabled(key))
        {
            return vec![];
        }
        let vulkan = self.api() == "vulkan";
        let mut choices = vec![];
        if self.target[if vulkan {
            "hasXeMfgDlssSrVk"
        } else {
            "hasXeMfgDlssSrDx12"
        }] == true
        {
            if !disabled(dlss[0]) {
                return vec![];
            }
            choices.push(dlss);
        }
        if self.target[if vulkan {
            "hasXeMfgVkUpscaler"
        } else {
            "hasXeMfgDx12Upscaler"
        }] == true
        {
            let scan = crate::library::inspection::scan_game(self.tx.root(), Some(self.exe));
            for (keys, xe) in [(xess, true), (fidelity, false)] {
                let mut filtered = scan.clone();
                filtered["upscalerFiles"] = Value::Array(
                    items(&scan["upscalerFiles"])
                        .iter()
                        .filter(|v| {
                            let name = string(&v["name"]).to_ascii_lowercase();
                            if xe {
                                name == "libxess.dll"
                            } else {
                                name.starts_with("amd_fidelityfx_")
                            }
                        })
                        .cloned()
                        .collect(),
                );
                if if vulkan {
                    routes::native_xemfg_vk_upscaler_present(&filtered)
                } else {
                    routes::native_xemfg_dx12_upscaler_present(&filtered)
                } {
                    if keys.iter().all(|key| !disabled(key)) {
                        return vec![];
                    }
                    choices.push(keys);
                }
            }
        }
        choices
            .into_iter()
            .next()
            .unwrap_or_default()
            .iter()
            .filter(|key| disabled(key))
            .map(|key| field("Inputs", key, "true"))
            .collect()
    }
    fn upgrade_host(&mut self) -> Result<Value> {
        let host = hosts::xemfg_host(self.exe)
            .ok_or_else(|| anyhow::anyhow!("OptiScaler 宿主已变化，请重新预览。"))?;
        if host["paired"] == true {
            return Ok(self.previous["hostUpgrade"].clone());
        }
        let dest = self.local(string(&host["name"]))?;
        shared::assert_host_unclaimed(self.tx, self.exe, &dest)?;
        let bundle = pack("xemfg-opti-host");
        let paired = member(bundle, "/OptiScaler.dll");
        self.copy(
            &self.source(bundle, paired)?,
            &dest,
            string(&paired["sha256"]),
            true,
        )?;
        ensure!(
            self.tx.digest(&dest)? == paired["sha256"],
            "配套宿主指纹不匹配。"
        );
        for item in items(&bundle["files"])
            .iter()
            .filter(|v| string(&v["path"]).ends_with(".txt"))
        {
            let file = self.local(&format!(
                "OptiScaler/plugins/MFG-Unlocker-Host-{}",
                basename(string(&item["path"]))
            ))?;
            if !self.tx.effective(&file).is_some_and(|p| matches(&p, item)) {
                self.copy(
                    &self.source(bundle, item)?,
                    &file,
                    string(&item["sha256"]),
                    false,
                )?;
            }
        }
        Ok(json!({"rel":self.tx.relative(&dest)?,"original":host["sha256"]}))
    }
    pub(super) fn xe_opti(&mut self) -> Result<()> {
        let host = hosts::xemfg_host(self.exe).unwrap_or_default();
        let mut target = self.target.clone();
        target["xeMfgOptiHost"] = host["support"].clone();
        if let Some(reason) = routes::xemfg_opti_reason(&target) {
            bail!(reason);
        }
        ensure!(
            self.graphics.as_object().is_none_or(|v| v
                .keys()
                .all(|k| matches!(k.as_str(), "upgradeHost" | "mfgPackageId")))
                && self
                    .graphics
                    .get("upgradeHost")
                    .is_none_or(Value::is_boolean),
            "XeMFG 插件倍率由 OptiScaler 的游戏内菜单设置。"
        );
        let upgrade = self.graphics["upgradeHost"] == true;
        ensure!(
            !upgrade || host["pluginFgInput"] != true,
            "当前宿主为 dashdogy {}，不自动降级为 1.7.2。如需 Vulkan XeFG 或 DLSSG 动态倍率，请手动更换宿主。",
            string(&host["hostVersion"])
        );
        let id = self.package_id("mfgPackageId");
        let engine = self.engine(&id, false)?;
        self.check_loaders()?;
        let config = self.local("OptiScaler.ini")?;
        let inputs = self.upscaler_fields(&self.read(&config)?.text);
        for (source, name) in [(pack(MOD), PLUGIN), (pack(NOTICE), LICENSE)] {
            let selected = engine.as_ref().filter(|_| name == PLUGIN);
            let item = selected.map_or(&source["files"][0], |v| &v.metadata);
            let src = match selected {
                Some(v) => v.file.clone(),
                None => self.source(source, item)?,
            };
            let dest = self.local(name)?;
            if !self.owned(&self.tx.relative(&dest)?)
                && self.tx.effective(&dest).is_some_and(|p| matches(&p, item))
            {
                continue;
            }
            self.copy(&src, &dest, string(&item["sha256"]), false)?;
        }
        let mut fields = opti::FIELDS
            .map(|(s, k, v)| field(s, k, v))
            .into_iter()
            .collect::<Vec<_>>();
        if !self.previous.is_object() {
            fields.push(field("FrameGen", "Enabled", "true"));
        }
        fields.extend(inputs);
        self.edit(&config, &[], &fields, true)?;
        let mut receipt = json!({"providerDir":self.tx.relative(&self.local("OptiScaler/plugins")?)?,
            "providerVersion":engine.as_ref().map_or(&pack(MOD)["version"],|v|&v.metadata["version"])});
        if let Some(engine) = engine {
            receipt["mfgPackageId"] = id.into();
            receipt["providerSha256"] = engine.metadata["sha256"].clone();
        }
        let previous = if upgrade {
            self.upgrade_host()?
        } else {
            self.previous["hostUpgrade"].clone()
        };
        if !previous.is_null() {
            receipt["hostUpgrade"] = previous;
        }
        self.manifest["graphicsRoute"] = receipt;
        Ok(())
    }
}
