use super::*;
use crate::pe::Pe;

// These are the old localization add-ons whose complete bytes the tool may
// upgrade in place. Independent add-ons with the same name stay untouched.
const PREVIOUS_32: [&str; 4] = [
    "0fc240e292a582b8e9c54045e66cbe51a5f0926920ca25bcd9749424f9ed9195",
    "5b15891ad240093e1e798540854824ac52f248a96703690132246ca172bf3faa",
    "d6fec692366bd9c2e79731c2bd913264f30f3b5c28ad8d50355768769a5e2d8c",
    "8df3d030160d9cc60b785320a8abe55b614a546743b0fd8bd498e9cc1543da3a",
];
const PREVIOUS_64: [&str; 4] = [
    "3005054c50b53af2443be40188f6954a0731e50195d9066fc69e278e8ce37c3e",
    "41f5e109dfcb24d56e656da8dee31dc4f013a552173aed9602c68adef9d0d4d5",
    "67c0f5728901a08e4ecb1584b1c0f0a04f8e970af6a4688fc7758e9393da5226",
    "d7af14c6e37c58a7b6e193ceb97106deb918c84a7c554a75026f5660fd72e960",
];

impl Install<'_> {
    fn catalog_copy(&mut self, id: &str, name: &str, dest: &Path, replace: bool) -> Result<()> {
        let pack = pack(id);
        let spec = member(pack, &format!("/{name}"));
        let source = if self.tx.effective(dest).is_some_and(|p| matches(&p, spec)) {
            dest.to_owned()
        } else {
            self.source(pack, spec)?
        };
        self.copy(&source, dest, string(&spec["sha256"]), replace)
    }
    fn monitor_loader(&mut self) -> Result<()> {
        if self.api() == "vulkan" {
            let current = file(&self.manifest["vulkanLayer"]["manifest"]);
            if current.is_none_or(|p| !self.tx.exists(p)) {
                self.register()?;
            }
            return Ok(());
        }
        let bits = self.bits();
        let info = details::monitor_host(
            self.target,
            string(&self.options["reshadeProxy"]),
            Some(self.tx),
        );
        ensure!(info.is_object(), "配置文件无效。");
        let wrappers = items(&info["missingWrappers"]);
        if !wrappers.is_empty() {
            let dir = storage::apply::ensure_dg_voodoo(self.tx, self.profile, self.payload)?;
            for name in wrappers.iter().map(string) {
                let source = dir
                    .join("MS")
                    .join(if bits == 32 { "x86" } else { "x64" })
                    .join(name);
                self.copy(
                    &source,
                    &self.local(name)?,
                    &storage::sha256(&source)?,
                    false,
                )?;
            }
            let initial = read_config(&dir.join("dgVoodoo.conf"))?;
            self.edit(&self.local("dgVoodoo.conf")?, initial.as_bytes(), &[], true)?;
        }
        let host = &info["host"];
        let chain = info["optiLoader"] == true
            && (host["installed"] != true || host["kind"] == "preloader");
        let name = format!("ReShade{bits}.dll");
        let hooks = items(&info["hooks"]).iter().map(string).collect::<Vec<_>>();
        let hook = if let Some(hook) = host["file"].as_str() {
            hook
        } else if chain {
            &name
        } else {
            hooks
                .iter()
                .copied()
                .find(|name| !self.tx.exists(&self.bin.join(name)))
                .ok_or_else(|| conflict(&hooks.join(" / ")))?
        };
        let dest = self.local(hook)?;
        let mut installed = false;
        if let Some(source) = self.tx.effective(&dest)
            && Version::open(&source).mentions("ReShade")
        {
            ensure!(
                Pe::open(&source)
                    .ok()
                    .flatten()
                    .and_then(|p| p.bitness(false, false))
                    == Some(bits),
                "已有 ReShade 架构不匹配。"
            );
            ensure!(
                crate::hardware::enhanced::hooks::addon(&source, true),
                "现有 ReShade 未提供 add-on 支持。"
            );
            installed = true;
        }
        if !installed || self.owned(&self.tx.relative(&dest)?) {
            self.catalog_copy("reshade", &name, &dest, false)?;
        }
        if chain {
            let config = self.local("OptiScaler.ini")?;
            ensure!(self.tx.exists(&config), "缺少 OptiScaler.ini。");
            self.edit(
                &config,
                &[],
                &[field("Plugins", "LoadReshade", "true")],
                true,
            )?;
            if self.active["route"] == "anr" {
                self.manifest["graphicsRoute"]["chainReShade"] = true.into();
            }
        }
        Ok(())
    }
    pub(super) fn monitor(&mut self) -> Result<()> {
        let settings_only = self.options["monitorSettingsOnly"] == true;
        let config = self.local("ReShade.ini")?;
        let mut fields = vec![];
        if settings_only {
            let existing =
                details::inspect_performance_monitor(self.tx.root(), self.target, &self.active);
            ensure!(
                existing["installed"] == true,
                "请先在附加组件中安装 F7 性能监控。"
            );
        } else {
            self.monitor_loader()?;
        }
        let current = self.read(&config)?.text;
        if let Some(n) = self.options["monitorMode"].as_u64() {
            fields.push(field("DLSS5Swapper.HUD", "Mode", n));
        } else if !settings_only {
            fields.push(field(
                "DLSS5Swapper.HUD",
                "Mode",
                ini::get(&current, "DLSS5Swapper.HUD", "Mode").unwrap_or("1"),
            ));
        }
        if let Some(n) = self.options["monitorCorner"].as_u64() {
            fields.push(field("DLSS5Swapper.HUD", "Corner", n));
        }
        if !settings_only {
            let bits = self.bits();
            let addon = format!("dlss5-zh-cn.addon{bits}");
            let folder = ini::get(&current, "ADDON", "AddonPath").unwrap_or(".");
            let path = std::path::absolute(self.bin.join(folder).join(&addon))?;
            let dest = self.tx.safe(&self.tx.relative(&path)?)?;
            let older = if bits == 32 {
                &PREVIOUS_32
            } else {
                &PREVIOUS_64
            };
            let replace = self.tx.exists(&dest) && older.contains(&self.tx.digest(&dest)?.as_str());
            self.catalog_copy("localization", &addon, &dest, replace)?;
            let enabled = ini::enable_addons(&current, &[&addon]);
            for section in ["", "ADDON"] {
                if let Some(value) = ini::get(&enabled, section, "DisabledAddons") {
                    fields.push(field(section, "DisabledAddons", value));
                }
            }
        }
        self.edit(&config, &[], &fields, true)
    }
}
