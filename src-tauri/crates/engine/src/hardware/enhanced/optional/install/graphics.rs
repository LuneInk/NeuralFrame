use super::*;
use crate::{hardware::enhanced::hooks, pe::Pe};
const PROXIES: [&str; 6] = [
    "dxgi.dll",
    "winmm.dll",
    "version.dll",
    "dinput8.dll",
    "dbghelp.dll",
    "d3d12.dll",
];
const LOADER: &str = "anr-vkloader.dll";
const RENO: &str = "renodx-dlss5.addon64";
const HOST: &str = "ReShade64.dll";
const NOTICE: &str = "《白银之城》使用 sm86 原版 0.4.3-bugfix2 与 XeSS 补帧时可能出现运动矢量兼容问题。可切回 DLSS。NeuralFrame 不会改写或锁定 Engine.ini。";

fn anr_files(hash: &str) -> Option<Value> {
    for id in ["anr", "anr-addon"] {
        let release = pack(id);
        if member(release, "/nvngx_dlssg.dll")["sha256"] == hash {
            let mut files = json!({});
            for item in items(&release["files"]) {
                if let Some((_, name)) = string(&item["path"]).split_once("/dlssg/") {
                    files[name] = item["sha256"].clone();
                }
            }
            return Some(files);
        }
    }
    let version = anr_version(hash)?;
    let mut files = HISTORY["B18"].clone();
    if let Some(changes) = HISTORY[version].as_object() {
        for (key, digest) in changes {
            files[key] = digest.clone();
        }
    }
    files["nvngx_dlssg.dll"] = hash.into();
    Some(files)
}

fn pack_file<'a>(release: &Value, item: &'a Value) -> Result<&'a str> {
    let prefix = format!("enhanced/{}/", string(&release["id"]));
    string(&item["path"])
        .strip_prefix(&prefix)
        .ok_or_else(|| anyhow::anyhow!("无效的组件目录。"))
}

impl Install<'_> {
    pub(super) fn reshade(&self) -> Result<Option<(String, bool)>> {
        let mut names = hooks::existing_proxy(self.bin, Some(self.tx))
            .into_iter()
            .collect::<Vec<_>>();
        for file in self.tx.read_dir(self.bin)? {
            if file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("asi"))
            {
                names.push(file.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
        names.extend(["ReShade32.dll".to_owned(), HOST.to_owned()]);
        for name in names {
            if let Some(file) = self.tx.effective(&self.local(&name)?)
                && Version::open(&file).mentions("ReShade")
            {
                return Ok(Some((name, hooks::addon(&file, true))));
            }
        }
        Ok(None)
    }

    // Old ANR releases left a private Vulkan loader behind. The complete
    // chain must be empty apart from that recognized loader.
    fn clear_legacy_tree(&mut self) -> Result<bool> {
        for name in ["OptiScaler.ini", "OptiScaler.dll", "OptiScaler.asi"] {
            if self.tx.exists(&self.local(name)?) {
                return Ok(false);
            }
        }
        for (name, symbol) in HOSTS["anr"]["hooks"].as_object().into_iter().flatten() {
            let Some(path) = self.tx.effective(&self.local(name)?) else {
                continue;
            };
            if Version::open(&path).mentions("OptiScaler") {
                return Ok(false);
            }
            if let Some(mut pe) = Pe::open(&path)?
                && pe.bitness(true, false) == Some(64)
                && pe.has_exports(&[string(symbol).to_owned()], None)
                && (matches(&path, &HOSTS["anr"]["previousHost"])
                    || matches(&path, member(pack("anr"), "/dxgi.dll"))
                    || (pe.has_exports(&[string(symbol).to_owned()], Some("OptiScaler.dll"))
                        && crate::scan::find_markers(
                            &path,
                            &[
                                "FGNvngxReplacement".into(),
                                "isn't a replacement or a custom provider".into(),
                            ],
                        )
                        .is_ok_and(|m| m.len() == 2)))
            {
                return Ok(false);
            }
        }
        let mut current = self.local("OptiScaler")?;
        if !self.tx.exists(&current) {
            return Ok(true);
        }
        if self.tx.exists(&self.local("OptiScaler.log")?) {
            return Ok(false);
        }
        let mut dirs = vec![];
        for name in ["custom", PROVIDER, "dlssg", LOADER] {
            if !self.tx.is_dir(&current) {
                return Ok(false);
            }
            let entries = self.tx.read_dir(&current)?;
            if entries.is_empty() {
                return Ok(true);
            }
            if entries.len() != 1
                || entries[0]
                    .file_name()
                    .is_none_or(|s| !s.eq_ignore_ascii_case(name))
            {
                return Ok(false);
            }
            dirs.push(current.clone());
            current = checked(&current, name)?;
        }
        let Some(file) = self.tx.effective(&current) else {
            return Ok(false);
        };
        if file.metadata()?.len() > 32 * 1024 * 1024
            || !Pe::open(&file)?.is_some_and(|mut pe| {
                pe.bitness(true, false) == Some(64)
                    && pe.has_exports(
                        &["vkGetInstanceProcAddr".into(), "vkGetDeviceProcAddr".into()],
                        Some("vulkan-1.dll"),
                    )
            })
        {
            return Ok(false);
        }
        self.tx.remove(&current)?;
        for dir in dirs.iter().rev() {
            self.tx.remove_empty(dir)?;
        }
        Ok(true)
    }
    fn check_conflicts(&mut self, anr: bool) -> Result<()> {
        if anr && self.previous.is_null() && !self.clear_legacy_tree()? {
            bail!("已有 OptiScaler，请选择 ANR 附加包。");
        }
        for name in [
            "RTXMFG-Universal.json",
            "MFG-Unlocker/RTXMFG-Universal.json",
            "rtx-encore.jsonc",
            "dlss5-feed.cfg",
            "renodx-mfgunlock.addon64",
            "MFGUnlocker.asi",
            PLUGIN,
            if anr {
                "dlssg_sm86.ini"
            } else {
                "OptiScaler.ini"
            },
        ] {
            if self.tx.exists(&self.local(name)?) {
                return Err(conflict(name));
            }
        }
        for name in PROXIES {
            let proxy = self.local(name)?;
            if !self.owned(&self.tx.relative(&proxy)?)
                && let Some(source) = self.tx.effective(&proxy)
            {
                let version = Version::open(&source);
                if version.mentions("OptiScaler") || version.mentions("RTX Encore") {
                    return Err(conflict(name));
                }
            }
        }
        Ok(())
    }
    fn prepare_neural(&mut self) -> Result<(bool, bool, bool)> {
        let mut chain = self.previous["chainReShade"] == true;
        let mut move_host = false;
        let mut update = false;
        if self.route == "anr"
            && self.previous.is_null()
            && self.api() == "dxgi"
            && let Some((name, true)) = self.reshade()?
            && matches!(
                name.to_ascii_lowercase().as_str(),
                "dxgi.dll" | "reshade64.dll"
            )
        {
            let file = self.local(&name)?;
            let bits = self
                .tx
                .effective(&file)
                .and_then(|p| Pe::open(&p).ok().flatten())
                .and_then(|pe| pe.bitness(false, false));
            ensure!(bits == Some(self.bits()), "已有 ReShade 架构不匹配。");
            move_host = name.eq_ignore_ascii_case("dxgi.dll");
            if move_host {
                self.copy(&file, &self.local(HOST)?, &self.tx.digest(&file)?, false)?;
                if let Some(monitor) = self.manifest.get_mut("performanceMonitor") {
                    remove(&mut monitor["files"], &self.tx.relative(&file)?);
                }
            }
            chain = true;
        }
        if self.graphics["neural"] == true {
            let host = self.reshade()?;
            if let Some((name, addon)) = &host {
                if name.eq_ignore_ascii_case(HOST) {
                    chain = true;
                }
                ensure!(*addon, "现有 ReShade 未提供 add-on 支持。");
            }
            if self.api() == "vulkan" {
                self.register()?;
            } else if host.is_none() {
                let release = pack("reshade");
                let item = member(release, "/ReShade64.dll");
                self.copy(
                    &self.source(release, item)?,
                    &self.local(HOST)?,
                    string(&item["sha256"]),
                    false,
                )?;
                chain = true;
            }
            let release = pack("renodx-nr");
            let item = items(&release["files"])
                .iter()
                .find(|v| v["path"] == RENO)
                .ok_or_else(|| anyhow::anyhow!("缺少神经渲染插件。"))?;
            let dest = self.local(RENO)?;
            if !self.tx.exists(&dest) || self.tx.digest(&dest)? != item["sha256"] {
                self.copy(
                    &self.source(release, item)?,
                    &dest,
                    string(&item["sha256"]),
                    false,
                )?;
            }
            update = true;
        } else if self.graphics["neural"] == false
            && (self.previous["neural"] == true
                || !matches!(
                    string(&self.manifest["neuralRendering"]["mode"]),
                    "" | "off"
                ))
        {
            update = true;
            let rel = self.tx.relative(&self.local(RENO)?)?;
            remove(&mut self.files, &rel);
        }
        Ok((chain, move_host, update))
    }
    fn select_pack(&mut self) -> Result<Value> {
        if !self.route.starts_with("sm86") {
            return Ok(pack(self.route).clone());
        }
        let previous = self
            .previous
            .is_object()
            .then(|| self.previous["buildId"].as_str().unwrap_or(self.route));
        let default = if self.route == "sm86" {
            "sm86-043-bugfix2-stock"
        } else {
            self.route
        };
        let id = self.graphics["buildId"]
            .as_str()
            .or(previous)
            .unwrap_or(default);
        let selected = sm86_pack(self.route, id, Some(self.profile))?;
        if let Some(old) = previous.filter(|&s| s != id) {
            let previous = sm86_pack(self.route, old, Some(self.profile))?;
            let next = items(&selected["files"])
                .iter()
                .map(|v| pack_file(&selected, v))
                .collect::<Result<HashSet<_>>>()?;
            for item in items(&previous["files"]) {
                let name = pack_file(&previous, item)?;
                if next.contains(name) {
                    continue;
                }
                let dest = self.local(name)?;
                let rel = self.tx.relative(&dest)?;
                if !self.owned(&rel) {
                    continue;
                }
                if self.previous["files"][&rel] != item["sha256"]
                    || !ownership::added(self.manifest, &rel)
                {
                    return Err(conflict(&rel));
                }
                self.tx.restore_tracked(self.manifest, &rel)?;
                remove(&mut self.files, &rel);
            }
        }
        Ok(selected)
    }
    fn sm86_config(
        &mut self,
        file: &Path,
        source: &Path,
        release: &Value,
        is_miles: bool,
        count: Option<u32>,
    ) -> Result<()> {
        let template = fs::read(source)?;
        let base = self.base(file, &template)?.text;
        let id = string(&release["id"]);
        let engine = self.graphics["engine"]
            .as_str()
            .or_else(|| ini::get(&base, "FrameGeneration", "Engine"))
            .unwrap_or("DLSS");
        let enabled = ini::get(&base, "General", "Enabled");
        if self.route == "sm86"
            && id == "sm86-043-bugfix2-stock"
            && engine == "XeSS"
            && enabled.is_none_or(|v| v == "1")
            && Path::new(&self.exe.to_string_lossy().to_lowercase())
                .ends_with(r"silverpalace\binaries\win64\silverpalaceclient-win64-shipping.exe")
        {
            self.tx.notice(NOTICE);
        }
        let frames = match count {
            Some(n) => n - 1,
            None => ini::get(&base, "FrameGeneration", "MaxGeneratedFrames")
                .unwrap_or("3")
                .parse::<u32>()
                .unwrap_or(u32::MAX),
        };
        ensure!(
            matches!(engine, "DLSS" | "XeSS")
                && (is_miles || frames >= 1)
                && frames <= if engine == "DLSS" { 5 } else { 3 },
            "所选引擎不支持当前倍率。"
        );
        let mut fields = vec![];
        if self.graphics["engine"].is_string() {
            fields.push(field("FrameGeneration", "Engine", engine));
        }
        fields.push(field("FrameGeneration", "MaxGeneratedFrames", frames));
        let sr = self.graphics["srMode"]
            .as_str()
            .or_else(|| ini::get(&base, "SuperResolution", "Mode"))
            .unwrap_or("Off");
        let extended = quality(self.route, id);
        ensure!(
            matches!(sr, "Off" | "M-INT8" | "L-INT8" | "M-FP16" | "L-FP16")
                || (extended && matches!(sr, "Auto-PERF" | "Auto-INT8" | "M-PERF" | "L-PERF")),
            "所选 sm86 版本不支持当前超分模式，请在游戏页选择受支持的模式。"
        );
        fields.push(field("SuperResolution", "Mode", sr));
        if extended {
            let quality: &[&str] = &["Quality", "Performance"];
            for (section, key, choices) in [
                ("DLSSG", "dlssQuality", quality),
                ("XeSSFG", "xessQuality", quality),
                (
                    "RayReconstruction",
                    "rrMode",
                    &["Off", "Mixed", "Performance"][..],
                ),
            ] {
                let value = self.graphics[key]
                    .as_str()
                    .or_else(|| ini::get(&base, section, "Mode"))
                    .unwrap_or(choices[0]);
                ensure!(choices.contains(&value), "无效的 sm86 配置：{section}");
                fields.push(field(section, "Mode", value));
            }
        } else if ["dlssQuality", "xessQuality", "rrMode"]
            .iter()
            .any(|&k| !string(&self.graphics[k]).is_empty())
        {
            bail!("所选 sm86 版本不支持这些质量设置。");
        }
        self.manifest["graphicsRoute"]["buildId"] = id.into();
        if is_miles {
            let count = (enabled != Some("0") && frames != 0).then_some(frames);
            self.manifest["graphicsRoute"]["milesProfile"] =
                registration::miles::schedule(self.tx, self.exe, count)?.into();
        } else if self.route == "sm86-delta" {
            let cache = registration::delta::register(self.tx, self.exe)?;
            fields.extend([
                field("Compatibility", "DeltaForceGeneratedFrames", frames),
                field("Compatibility", "DeltaForcePrivateStreamline", 1),
                field("Compatibility", "DeltaForceRuntimeId", string(&cache["id"])),
            ]);
            self.manifest["graphicsRoute"]["deltaCache"] = cache;
        }
        self.edit(file, &template, &fields, false)
    }
    pub(super) fn graphics(&mut self) -> Result<bool> {
        let release = self.select_pack()?;
        let addon = self.route == "anr-addon";
        let anr = self.route.starts_with("anr");
        let (chain, move_host, update) = self.prepare_neural()?;
        if chain {
            self.manifest["graphicsRoute"]["chainReShade"] = true.into();
        }
        let default =
            if self.api() == "vulkan" || (!move_host && self.tx.exists(&self.local("dxgi.dll")?)) {
                "winmm.dll"
            } else {
                "dxgi.dll"
            };
        let proxy = self.previous["proxy"]
            .as_str()
            .unwrap_or(default)
            .to_owned();
        if self.route == "anr" {
            self.manifest["graphicsRoute"]["proxy"] = proxy.clone().into();
        }
        let opti = self.local("OptiScaler.ini")?;
        let mut provider = self.local(&format!("OptiScaler/custom/{PROVIDER}"))?;
        let mut previous_provider = None;
        if addon {
            ensure!(
                hosts::supports_host_staged(
                    self.exe,
                    self.api(),
                    "FGNvngxReplacement",
                    Some(self.tx)
                ),
                "ANR 附加包需要当前游戏可加载、支持自定义帧生成提供程序的 OptiScaler。"
            );
            provider = addon_base(self.tx.root(), self.bin, &self.read(&opti)?.text)?;
            if self.previous.is_null() && self.tx.exists(&provider) {
                let binary = checked(&provider, "dlssg/nvngx_dlssg.dll")?;
                if !self.tx.exists(&binary) {
                    return Err(conflict(&provider.to_string_lossy()));
                }
                previous_provider = anr_files(&self.tx.digest(&binary)?);
                if previous_provider.is_none() {
                    return Err(conflict(&binary.to_string_lossy()));
                }
            }
            ensure!(
                self.previous["providerDir"].is_null()
                    || self.previous["providerDir"] == self.tx.relative(&provider)?,
                "OptiScaler 组件目录已变化，请先还原之前的部署。"
            );
        } else {
            self.check_conflicts(anr)?;
        }
        let is_miles = self.route == "sm86-delta" && miles(self.exe);
        let max = if anr || self.graphics["engine"] != "XeSS" {
            6
        } else {
            4
        };
        let count = self.graphics["multiplier"]
            .as_u64()
            .filter(|n| *n <= max && *n >= if is_miles { 1 } else { 2 })
            .map(|n| n as u32);
        ensure!(
            self.graphics.get("multiplier").is_none() || count.is_some(),
            "补帧倍率超出此引擎范围。"
        );
        ensure!(
            self.graphics.get("engine").is_none()
                || matches!(string(&self.graphics["engine"]), "DLSS" | "XeSS"),
            "未知的补帧引擎。"
        );
        ensure!(
            self.graphics.get("sceneCut").is_none_or(Value::is_boolean),
            "切镜保护参数无效。"
        );
        let dir = checked(&provider, "dlssg")?;
        let loader = if !anr {
            false
        } else if let Some(v) = self.previous["generatedLoader"].as_bool() {
            v
        } else if self.previous.is_object() {
            let rel = self.tx.relative(&dir)?;
            items(&self.manifest["addedDirs"]).iter().any(|v| *v == rel)
        } else {
            !self.tx.exists(&checked(&dir, LOADER)?)
        };
        for item in items(&release["files"]) {
            let source = self.source(&release, item)?;
            let name = pack_file(&release, item)?;
            let dest = if addon {
                checked(provider.parent().unwrap_or(self.bin), name)?
            } else {
                self.local(if self.route == "anr" && name == "dxgi.dll" {
                    &proxy
                } else {
                    name
                })?
            };
            if name.ends_with("/nr_fg.ini") {
                let mut fields = vec![];
                if let Some(n) = count {
                    fields.push(field("", "max_generated", n - 1));
                }
                if let Some(cut) = self.graphics["sceneCut"].as_bool() {
                    fields.push(field("", "scene_cut", u8::from(cut)));
                }
                let allow = previous_provider.is_some()
                    || self.previous["shared"][self.tx.relative(&dest)?].is_object();
                self.edit(&dest, &fs::read(source)?, &fields, allow)?;
            } else if name == "OptiScaler.ini" {
                let fields = if chain {
                    vec![field("Plugins", "LoadReshade", "true")]
                } else {
                    vec![]
                };
                self.edit(&dest, &fs::read(source)?, &fields, false)?;
            } else if name == "dlssg_sm86.ini" {
                self.sm86_config(&dest, &source, &release, is_miles, count)?;
            } else {
                let mut replace = move_host && name == "dxgi.dll";
                if let Some(previous) = &previous_provider
                    && self.tx.exists(&dest)
                {
                    let rel = relative(&dir, &dest).replace('\\', "/");
                    let digest = previous[rel].as_str().unwrap_or(string(&item["sha256"]));
                    replace = self.tx.digest(&dest)? == digest;
                }
                self.copy(&source, &dest, string(&item["sha256"]), replace)?;
            }
        }
        if addon {
            self.edit(
                &opti,
                &[],
                &[
                    field("FrameGen", "FGInput", "nvngxfg"),
                    field("FrameGen", "FGNvngxReplacement", PROVIDER),
                    field("FrameGen", "DisableHudless", "false"),
                ],
                true,
            )?;
            self.manifest["graphicsRoute"] = json!({"providerDir":self.tx.relative(&provider)?});
        }
        if anr {
            self.manifest["graphicsRoute"]["generatedLoader"] = loader.into();
        }
        if let Some(selection) = self.graphics.get("nativeRuntimes") {
            self.native_runtimes(selection)?;
        }
        Ok(update)
    }
}
