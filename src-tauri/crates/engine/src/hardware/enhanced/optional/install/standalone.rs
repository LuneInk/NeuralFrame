//! Standalone XeMFG and explicit scene-feed installation. Validate every
//! consumer, companion and destination before staging a single write.
use super::{
    selection::{Engine, Intel},
    *,
};
use crate::library::{inspection::scan_game, with_game_api};
use regex::Regex;
const PROXY: &str = "version.dll";
const INTEL_DIR: &str = "RTXMFG-XeSS";

struct Entry {
    name: String,
    source: PathBuf,
    item: Value,
    bundle: &'static Value,
}
struct Pending {
    source: PathBuf,
    dest: PathBuf,
    sha: Value,
    before: Value,
}

fn source_failure(bundle: &Value) -> anyhow::Error {
    Failure(json!({"ok":false,"code":"errGraphicsRoute","message":format!("请重新准备组件：{}",string(&bundle["name"])),
        "dependencies":[format!("runtime:{}",string(&bundle["id"]))]})).into()
}

impl Install<'_> {
    fn scene_renderer(&mut self) -> Result<()> {
        let scan = scan_game(self.tx.root(), Some(self.exe));
        let scanned = std::iter::once(&scan["chosen"])
            .chain(items(&scan["exeCandidates"]))
            .find(|v| same(string(&v["path"]), &self.exe.to_string_lossy()))
            .ok_or_else(|| anyhow::anyhow!("所选游戏程序不在当前扫描结果中，请重新选择。"))?;
        if self.tx.preview() {
            self.tx.observed_target_exe = Some(self.exe.to_owned());
        }
        let mut target = self.target.clone();
        for (key, value) in scanned.as_object().into_iter().flatten() {
            target[key] = value.clone();
        }
        let api = string(&self.options["apiOverride"]);
        if !matches!(api, "" | "auto") {
            let resolved = with_game_api(&json!({"chosen":scanned}), api);
            let chosen = &resolved["chosen"];
            let allowed = items(&scanned["apiChoices"])
                .iter()
                .any(|c| c["api"] == chosen["api"] && c["label"] == chosen["apiLabel"]);
            if string(&scanned["api"]).is_empty()
                || scanned["api"] == "dxgi" && scanned["apiLabel"] != "DirectX 10"
                || allowed
            {
                copy_keys(&mut target, chosen, &["api", "apiLabel"]);
            }
        } else if scanned["api"] == "dxgi"
            && matches!(
                string(&scanned["apiLabel"]),
                "DirectX 11/12" | "DirectX (DXGI)"
            )
            && matches!(
                string(&self.target["apiLabel"]),
                "DirectX 11" | "DirectX 12"
            )
        {
            target["apiLabel"] = self.target["apiLabel"].clone();
        }
        target["bitness"] = scanned["bitness"].clone();
        for key in ["emulator", "xeMfgOptiHost"] {
            if target[key].is_null() {
                target[key] = self.target[key].clone();
            }
        }
        for key in [
            "launcherProtected",
            "antiCheatWarning",
            "hasNativeDlss",
            "hasNativeDlssFg",
            "hasGameStreamlineFg",
            "hasOptiScalerConfig",
            "optiFgHost",
        ] {
            target[key] = (scanned[key] == true || self.target[key] == true).into();
        }
        if let Some(reason) = routes::scene_feed_reason(&target) {
            bail!(reason);
        }
        copy_keys(
            &mut self.manifest["game"],
            &target,
            &["api", "apiLabel", "bitness"],
        );
        Ok(())
    }
    fn vendor(&mut self) -> Result<String> {
        let scene = self.route == "mfg-scene-feed";
        if scene {
            self.scene_renderer()?;
            for key in self.graphics.as_object().into_iter().flat_map(|m| m.keys()) {
                ensure!(
                    matches!(
                        key.as_str(),
                        "mfgPackageId" | "intelPackageId" | "multiplier"
                    ),
                    "MFG 场景输入不支持此设置：{key}"
                );
            }
        }
        let settings = self.graphics;
        ensure!(
            settings
                .get("multiplier")
                .is_none_or(migration::valid_frames),
            "{}",
            if scene {
                "MFG 场景输入倍率需要为 2–6 的整数。"
            } else {
                "独立 XeMFG 固定倍率需要为 2–6 的整数。"
            }
        );
        if scene {
            let plan = routes::scene_feed_gpu_plan(
                &json!({"name":self.options["gpuName"],"nvidiaPresent":self.options["nvidiaPresent"]}),
            );
            let vendor = plan["vendor"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("{}", string(&plan["reason"])))?;
            ensure!(
                vendor != "nvidia" || string(&settings["intelPackageId"]).is_empty(),
                "NVIDIA RTX 场景输入使用 RTXMFG-Streamline 补件，不需选择 Intel XeSS 组合。"
            );
            ensure!(
                !self.previous["vendor"].is_string() || self.previous["vendor"] == vendor,
                "当前游戏已按其他显卡路径部署 MFG 场景输入，请先一键卸载并恢复后再切换。"
            );
            return Ok(vendor.to_owned());
        }
        if let Some(mode) = settings.get("xeMode") {
            static GPU: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"(?i)\bRTX\s*(?:20|30|40|50)\d\d").unwrap());
            ensure!(
                matches!(string(mode), "auto" | "compatibility")
                    && self.target["apiLabel"] == "DirectX 12"
                    && self.target["hasGameStreamlineFg"] == true
                    && GPU.is_match(string(&self.options["gpuName"])),
                "游戏内帧生成开关需要 RTX 20–50 系列、DX12 和原生 Streamline 帧生成。"
            );
        }
        ensure!(
            settings["neural"] != true && settings.get("engine").is_none_or(|v| v == "XeSS"),
            "独立 XeMFG 仅支持 XeSS 帧生成。"
        );
        Ok(String::new())
    }
    fn conflicts(&self, scene: bool) -> Result<()> {
        for name in [
            "MFGUnlocker.asi",
            PLUGIN,
            "OptiScaler.ini",
            "OptiScaler/OptiScaler.ini",
            "renodx-mfgunlock.addon64",
            "dlssg_sm86.ini",
            "rtx-encore.jsonc",
            "dlss5-feed.cfg",
            "renodx-dlss5.addon64",
            "renodx-dlss.addon64",
        ] {
            if !scene && name.starts_with("renodx-dlss") {
                continue;
            }
            if self.tx.exists(&self.local(name)?) {
                return Err(conflict(name));
            }
        }
        let competitors = [
            &pack(MOD)["files"][0],
            &pack("mfg-optiscaler-170")["files"][0],
            member(pack("encore"), "/rtx-encore.dll"),
            member(pack("anr"), "/dxgi.dll"),
        ];
        for stem in [
            "dinput8",
            "winmm",
            "d3d9",
            "d3d10",
            "d3d11",
            "d3d12",
            "dxgi",
            "dsound",
            "wininet",
            "winhttp",
            "binkw64",
            "bink2w64",
            "xinput1_1",
            "xinput1_2",
            "xinput1_3",
            "xinput1_4",
            "xinput9_1_0",
            "xinputuap",
        ] {
            let name = format!("{stem}.dll");
            let Some(file) = self.tx.effective(&self.local(&name)?) else {
                continue;
            };
            let version = Version::open(&file);
            if competitors.iter().any(|spec| matches(&file, spec))
                || [
                    "MFG Unlocker",
                    "MFGUnlocker.dll",
                    "RTXMFG.dll",
                    "OptiScaler",
                ]
                .iter()
                .any(|marker| version.mentions(marker))
            {
                return Err(conflict(&name));
            }
        }
        Ok(())
    }
    fn entries(
        &self,
        engine: Option<&Engine>,
        intel: Option<&Intel>,
        vendor: &str,
    ) -> Result<Vec<Entry>> {
        let release = pack(MOD);
        let dll = member(release, "/MFGUnlocker.dll");
        let mut entries = vec![Entry {
            name: PROXY.into(),
            bundle: release,
            item: engine.map_or(dll, |v| &v.metadata).clone(),
            source: match engine {
                Some(v) => v.file.clone(),
                None => checked(self.payload, string(&dll["path"]))?,
            },
        }];
        let notice = pack(NOTICE);
        let license = &notice["files"][0];
        let local = engine
            .filter(|_| !vendor.is_empty())
            .and_then(|v| v.notice.clone());
        entries.push(Entry {
            name: basename(string(&license["path"])).into(),
            bundle: notice,
            item: license.clone(),
            source: match local {
                Some(path) => path,
                None => checked(self.payload, string(&license["path"]))?,
            },
        });
        if vendor == "nvidia" {
            let engine = engine.ok_or_else(|| anyhow::anyhow!("缺少 MFG 组件包。"))?;
            for (name, source, item) in &engine.companions {
                entries.push(Entry {
                    name: name.clone(),
                    source: source.clone(),
                    item: item.clone(),
                    bundle: release,
                });
            }
        } else {
            let bundle = pack(INTEL);
            for spec in items(&bundle["files"]) {
                let member = basename(string(&spec["path"]));
                let (source, item) = match intel {
                    Some(sdk) => (
                        components::safe(&sdk.directory, member)?,
                        &sdk.files[member],
                    ),
                    None => (checked(self.payload, string(&spec["path"]))?, spec),
                };
                entries.push(Entry {
                    name: format!(r"{INTEL_DIR}\{member}"),
                    source,
                    item: item.clone(),
                    bundle,
                });
            }
        }
        Ok(entries)
    }
    fn can_replace(&self, entry: &Entry, owned: &str, scene: bool) -> bool {
        if owned.is_empty() {
            return false;
        }
        if scene {
            return true;
        }
        if entry.name == PROXY {
            return components::engine_info(MOD, owned)["verified"] == true
                || components::patches::Index::read(self.profile)
                    .engine(MOD, owned)
                    .is_some();
        }
        if entry.bundle["id"] != INTEL {
            return false;
        }
        let name = basename(&entry.name);
        let old = if self.previous["intelPackageId"].is_string() {
            &self.previous["intelFiles"][name]
        } else {
            member(pack(INTEL), &format!("/{name}"))
        };
        old["sha256"] == owned
    }
    fn pending(&mut self, entries: Vec<Entry>, scene: bool) -> Result<Vec<Pending>> {
        let mut plans = Vec::new();
        for entry in entries {
            if scene && !matches(&entry.source, &entry.item) {
                return Err(source_failure(entry.bundle));
            }
            let dest = self.local(&entry.name)?;
            if self
                .tx
                .effective(&dest)
                .is_some_and(|file| matches(&file, &entry.item))
            {
                continue;
            }
            let rel = self.tx.relative(&dest)?;
            let existing = self.tx.exists(&dest);
            let owned = &self.previous["files"][&rel];
            if existing
                && (!self.can_replace(&entry, string(owned), scene)
                    || ownership::hash(self.tx, &dest)? != *owned)
            {
                if entry.name == PROXY {
                    bail!(
                        "{} {} 需要此入口，请在原工具中核对。",
                        review::occupied(&dest),
                        if scene { "场景输入" } else { "XeMFG" }
                    );
                }
                return Err(conflict(&entry.name));
            }
            if !scene && !matches(&entry.source, &entry.item) {
                return Err(source_failure(entry.bundle));
            }
            let sha = entry.item["sha256"].clone();
            self.files[rel] = sha.clone();
            plans.push(Pending {
                source: entry.source,
                dest,
                sha,
                before: if existing { owned.clone() } else { Value::Null },
            });
        }
        Ok(plans)
    }
    pub(super) fn standalone(&mut self) -> Result<Value> {
        let vendor = self.vendor()?;
        let scene = !vendor.is_empty();
        if !self.previous.is_object()
            && let Some(reason) = review::reservation(&self.local(PROXY)?)
        {
            bail!(reason);
        }
        let package_id = self.package_id("mfgPackageId");
        let selected = self.engine(&package_id, vendor == "nvidia")?;
        let intel_id = self.package_id("intelPackageId");
        let intel = if vendor == "nvidia" {
            None
        } else {
            self.intel(&intel_id)?
        };
        self.conflicts(scene)?;
        let entries = self.entries(selected.as_ref(), intel.as_ref(), &vendor)?;
        let pending = self.pending(entries, scene)?;
        let engine = selected.as_ref().map_or(&Value::Null, |v| &v.metadata);
        let plan = self.migration(engine, &vendor)?;
        let mut receipt = plan.receipt.clone();
        receipt["files"] = self.files.take();
        receipt["proxy"] = PROXY.into();
        receipt["version"] = engine
            .get("version")
            .unwrap_or(&pack(MOD)["version"])
            .clone();
        if scene {
            receipt["vendor"] = vendor.clone().into();
            receipt["streamlineInstalled"] = (vendor == "nvidia").into();
            receipt["xeMfgInstalled"] = (vendor == "xemfg").into();
        }
        if let Some(sdk) = intel {
            receipt["intelPackageId"] = intel_id.into();
            receipt["intelVersion"] = sdk.version;
            receipt["intelFiles"] = sdk.files;
        }
        if selected.is_some() {
            receipt["mfgPackageId"] = package_id.into();
            receipt["providerSha256"] = engine["sha256"].clone();
        }
        self.manifest["graphicsRoute"] = receipt;
        for item in pending {
            self.tx.copy_tracked(
                self.manifest,
                &item.source,
                &item.dest,
                &json!({"kind":"addon","expectedBefore":item.before}),
            )?;
            ensure!(
                self.tx.digest(&item.dest)? == item.sha,
                "部署后组件指纹不匹配：{}",
                item.dest.file_name().unwrap_or_default().to_string_lossy()
            );
        }
        plan.commit(self.tx, self.manifest)?;
        if engine["capabilities"]["modFolder"] != true {
            let dir = self.local("MFG-Unlocker")?;
            if self.tx.is_dir(&dir) && self.tx.read_dir(&dir)?.is_empty() {
                self.tx.remove_empty(&dir)?;
            }
        }
        self.tx.save_manifest(self.manifest)?;
        Ok(self.manifest.clone())
    }
}
