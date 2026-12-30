//! Read-only OptiScaler host checks shared by the scanner and route preflight.
//! Known releases must match their complete pinned digest. An external build
//! also needs a matching PE, export, capability and unambiguous INI.
use super::{
    HashMap, HashSet, LazyLock, Path, PathBuf, Pe, Value, Version, basename, json, key, parent,
    resolve, storage,
};
use crate::{
    library::{read_metadata, steam},
    runtime::catalog,
    scan::find_markers,
    storage::transaction::Transaction,
};

static HOSTS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../../../src/core/scan-hosts.json"))
        .expect("built-in host metadata")
});

fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn files(id: &str) -> &'static [Value] {
    let pack = rows(&catalog()["packs"])
        .iter()
        .find(|item| item["id"] == id)
        .expect("built-in host pack");
    rows(&pack["files"])
}

fn matches(file: &Path, item: &Value) -> bool {
    file.metadata()
        .is_ok_and(|m| m.is_file() && item["size"] == m.len())
        && storage::sha256(file).is_ok_and(|digest| item["sha256"] == digest)
}

/// The host reads UTF-8 INI (optionally BOM-prefixed). A duplicated setting
/// relevant to this host makes the configuration ambiguous. Unrelated duplicate
/// settings do not make an otherwise supported host unusable.
pub struct Config {
    fields: HashMap<String, HashMap<String, String>>,
    duplicate_sections: HashSet<String>,
    duplicate_keys: HashSet<(String, String)>,
}

impl Config {
    pub fn load(file: &Path) -> Option<Self> {
        let bytes = read_metadata(file, 1024 * 1024)?;
        Self::decode(&bytes)
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > 1024 * 1024 {
            return None;
        }
        let text = std::str::from_utf8(bytes).ok()?;
        Self::parse(text.strip_prefix('\u{feff}').unwrap_or(text))
    }

    pub fn parse(text: &str) -> Option<Self> {
        if text.contains('\0') || text.replace("\r\n", "\n").contains('\r') {
            return None;
        }
        let mut config = Self {
            fields: HashMap::new(),
            duplicate_sections: HashSet::new(),
            duplicate_keys: HashSet::new(),
        };
        let mut section = String::new();
        for line in text.lines() {
            let line = line.trim();
            if let Some((name, trailing)) = line.strip_prefix('[').and_then(|s| s.split_once(']')) {
                if name.is_empty() {
                    continue;
                }
                if !trailing.is_empty() || name.trim() != name {
                    return None;
                }
                section = name.to_lowercase();
                if config.fields.contains_key(&section) {
                    config.duplicate_sections.insert(section.clone());
                }
                config.fields.entry(section.clone()).or_default();
            } else if !line.starts_with([';', '#'])
                && let Some((field, value)) = line.split_once('=')
                && let Some(fields) = config.fields.get_mut(&section)
            {
                let name = field.trim().to_lowercase();
                match fields.entry(name) {
                    std::collections::hash_map::Entry::Occupied(entry) => {
                        config
                            .duplicate_keys
                            .insert((section.clone(), entry.key().clone()));
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(value.trim().to_owned());
                    }
                }
            }
        }
        (!config.fields.is_empty()).then_some(config)
    }

    pub fn unambiguous(&self, keys: &Value) -> bool {
        !self
            .duplicate_sections
            .iter()
            .any(|section| keys.get(section).is_some())
            && !self
                .duplicate_keys
                .iter()
                .any(|(section, field)| rows(&keys[section]).iter().any(|s| s == field))
    }

    pub fn get(&self, section: &str, field: &str) -> Option<&str> {
        self.fields
            .get(&section.to_lowercase())?
            .get(&field.to_lowercase())
            .map(String::as_str)
    }

    fn is(&self, section: &str, field: &str, value: &str) -> bool {
        self.get(section, field)
            .unwrap_or("auto")
            .eq_ignore_ascii_case(value)
    }

    pub fn default_path(&self, section: &str, field: &str, bin: &Path, expected: &str) -> bool {
        let Some(value) = self.get(section, field) else {
            return true;
        };
        if value.is_empty() {
            return !field.eq_ignore_ascii_case("OptiDllPath");
        }
        value.eq_ignore_ascii_case("auto") || key(&bin.join(value)) == key(&bin.join(expected))
    }

    pub fn has_section(&self, name: &str) -> bool {
        self.fields.contains_key(&name.to_lowercase())
    }

    pub fn accepts(&self, exe: &Path, frame_generation: bool) -> bool {
        if frame_generation && self.is("FakeNvApi", "ForceXeLL", "true") {
            return false;
        }
        let name = basename(exe).to_lowercase();
        if !self.is("ProcessFilter", "TargetProcessName", "auto")
            && !self.is("ProcessFilter", "TargetProcessName", &name)
        {
            return false;
        }
        let list = self
            .get("ProcessFilter", "ProcessExclusionList")
            .unwrap_or("auto")
            .to_lowercase();
        if list == "auto" {
            !rows(&HOSTS["xemfg"]["defaultExcluded"])
                .iter()
                .any(|item| item == &name)
        } else {
            !list.split('|').any(|s| s == name)
        }
    }
}

struct Host<'a> {
    exe: &'a Path,
    bin: &'a Path,
    config: Config,
    imports: Vec<String>,
}

impl<'a> Host<'a> {
    fn read(exe: &'a Path) -> Option<Self> {
        Self::staged(exe, None)
    }
    fn staged(exe: &'a Path, tx: Option<&Transaction>) -> Option<Self> {
        let bin = parent(exe);
        let file = storage::checked_child(bin, "OptiScaler.ini").ok()?;
        let config = match tx {
            Some(tx) => match tx.effective(&file) {
                Some(source) => Config::load(&source)?,
                None => Config::decode(&tx.read(&file).ok()?)?,
            },
            None => Config::load(&file)?,
        };
        let mut pe = Pe::open(exe).ok()??;
        if pe.bitness(false, true) != Some(64) {
            return None;
        }
        Some(Self {
            exe,
            bin,
            config,
            imports: pe.imports().unwrap_or_default(),
        })
    }

    fn imports(&self, name: &str) -> bool {
        self.imports.iter().any(|s| s == name)
    }

    fn libraries(&self, field: &str, expected: &str) -> bool {
        self.config
            .default_path("Libraries", field, self.bin, expected)
    }

    fn plugin_path(&self) -> bool {
        self.config
            .default_path("Plugins", "Path", self.bin, "OptiScaler/plugins")
    }

    fn supports(&self, api: &str, capability: &str) -> bool {
        self.supports_staged(api, capability, None)
    }
    fn supports_staged(&self, api: &str, capability: &str, tx: Option<&Transaction>) -> bool {
        let info = &HOSTS["anr"];
        let keys = &info["keys"][capability];
        if !matches!(api, "dxgi" | "vulkan")
            || !keys.is_object()
            || !self.config.unambiguous(keys)
            || !self.config.accepts(self.exe, capability != "LoadReShade")
        {
            return false;
        }
        let asi = capability == "LoadAsiPlugins";
        if asi
            && (storage::checked_child(self.bin, "OptiScaler/plugins/MFGUnlocker.asi").is_err()
                || !self.plugin_path()
                || (self
                    .config
                    .get("Plugins", "Path")
                    .is_none_or(|s| s.is_empty() || s.eq_ignore_ascii_case("auto"))
                    && !self.libraries("OptiDllPath", "OptiScaler")))
        {
            return false;
        }
        let needs_xe = asi && self.config.is("FrameGen", "FGInput", "xefg");
        for (name, hook) in info["hooks"].as_object().unwrap() {
            if !(api != "vulkan" && matches!(name.as_str(), "dxgi.dll" | "d3d12.dll")
                || self.imports(name))
            {
                continue;
            }
            let Ok(file) = storage::checked_child(self.bin, name) else {
                return false;
            };
            let file = if let Some(tx) = tx {
                let Some(file) = tx.effective(&file) else {
                    continue;
                };
                file
            } else {
                file
            };
            let Ok(Some(mut pe)) = Pe::open(&file) else {
                continue;
            };
            let symbols = [hook.as_str().unwrap().to_owned()];
            if pe.bitness(true, false) != Some(64) || !pe.has_exports(&symbols, None) {
                continue;
            }
            let exact = matches(&file, &info["previousHost"])
                || files("anr")
                    .iter()
                    .any(|item| item["archivePath"] == "game/dxgi.dll" && matches(&file, item));
            if exact && !needs_xe {
                return true;
            }
            let version = Version::read(&mut pe);
            if !exact
                && !version.mentions("OptiScaler")
                && !pe.has_exports(&symbols, Some("OptiScaler.dll"))
            {
                continue;
            }
            let mut required = Vec::new();
            if !exact {
                required.push(capability.to_owned());
                if asi {
                    if !version.number().is_some_and(|v| v.starts_with("10.")) {
                        continue;
                    }
                    required.push("OverrideInterpolationCount".to_owned());
                }
                if capability == "FGNvngxReplacement" {
                    required.push("isn't a replacement or a custom provider".to_owned());
                }
            }
            if needs_xe {
                required.push("XeFG input hooks:".to_owned());
            }
            if find_markers(&file, &required).is_ok_and(|m| m.len() == required.len()) {
                return true;
            }
        }
        false
    }

    fn xemfg(&self) -> Option<Value> {
        let info = &HOSTS["xemfg"];
        if !self.config.unambiguous(&info["keys"])
            || !self.config.accepts(self.exe, true)
            || !self.plugin_path()
            || !self.libraries("OptiDllPath", "OptiScaler")
        {
            return None;
        }
        let current = files("xemfg-opti-host").iter().find(|item| {
            item["path"]
                .as_str()
                .is_some_and(|s| s.ends_with("/OptiScaler.dll"))
        })?;
        let mut found = None;
        for name in rows(&info["hostNames"]).iter().filter_map(Value::as_str) {
            let imported = self.imports(name);
            if !matches!(name, "dxgi.dll" | "d3d12.dll" | "winmm.dll") && !imported {
                continue;
            }
            let file = storage::checked_child(self.bin, name).ok()?;
            let Some(item) = std::iter::once(current)
                .chain(rows(&info["hosts"]))
                .find(|item| matches(&file, item))
            else {
                continue;
            };
            if found.is_some() {
                return None;
            }
            let paired = item["sha256"] == current["sha256"];
            let vulkan = (paired || item["vulkan"] == true) && (name == "winmm.dll" || imported);
            let mut host = json!({"name":name,"sha256":item["sha256"], "paired":paired || item["legacy"] == true,
                "support":if vulkan { "dx12-vulkan" } else { "dx12" }});
            if paired {
                host["hostVersion"] = json!("mfgunlocker-v1.7.2");
            }
            for field in ["hostVersion", "pluginFgInput", "legacyDynamicDlssg"] {
                if let Some(value) = item.get(field) {
                    host[field] = value.clone();
                }
            }
            found = Some(host);
        }
        let found = found?;
        for item in files("xemfg-intel") {
            let name = basename(Path::new(item["path"].as_str()?));
            if !name.ends_with(".dll") {
                continue;
            }
            let rel = format!("OptiScaler/{name}");
            let field = if name == "libxell.dll" {
                "XeLLPath"
            } else {
                "XeFGPath"
            };
            if !self.libraries(field, &rel)
                || !matches(&storage::checked_child(self.bin, &rel).ok()?, item)
            {
                return None;
            }
        }
        Some(found)
    }

    fn optifg(&self) -> Option<&'static str> {
        let info = &HOSTS["optifg"];
        if !self.config.unambiguous(&info["keys"])
            || !self.config.accepts(self.exe, true)
            || !self.libraries("OptiDllPath", "OptiScaler")
        {
            return None;
        }
        let mut version = None;
        for name in rows(&info["proxies"]).iter().filter_map(Value::as_str) {
            let path = storage::checked_child(self.bin, name).ok()?;
            let Some(host) = rows(&info["hosts"])
                .iter()
                .find(|item| matches(&path, item))
            else {
                continue;
            };
            if version.is_some()
                || (!matches!(name, "dxgi.dll" | "d3d12.dll") && !self.imports(name))
            {
                return None;
            }
            version = host["version"].as_str();
        }
        let version = version?;
        let extra = self
            .config
            .is("Upscalers", "Dx12Upscaler", "xess")
            .then_some(&info["xeSr"]);
        for item in rows(&info["libraries"]).iter().chain(extra) {
            let rel = format!("OptiScaler/{}", item["name"].as_str()?);
            if !self.libraries(item["key"].as_str()?, &rel)
                || !matches(&storage::checked_child(self.bin, &rel).ok()?, item)
            {
                return None;
            }
        }
        Some(version)
    }
}

pub fn supports_host(exe: &Path, api: &str, capability: &str) -> bool {
    Host::read(exe).is_some_and(|host| host.supports(api, capability))
}
pub fn supports_host_staged(
    exe: &Path,
    api: &str,
    capability: &str,
    tx: Option<&Transaction>,
) -> bool {
    Host::staged(exe, tx).is_some_and(|host| host.supports_staged(api, capability, tx))
}

pub fn xemfg_host(exe: &Path) -> Option<Value> {
    Host::read(exe)?.xemfg()
}

pub fn optifg_host(exe: &Path) -> Option<&'static str> {
    Host::read(exe)?.optifg()
}

pub fn private_runtime_folders(candidates: &[Value]) -> Vec<PathBuf> {
    let mut dirs = HashSet::new();
    let mut private = Vec::new();
    for row in candidates {
        let Some(exe) = row["path"].as_str().map(Path::new) else {
            continue;
        };
        let bin = parent(exe);
        if dirs.contains(bin) {
            continue;
        }
        let Some(host) = Host::read(exe) else {
            continue;
        };
        let Some(configured) = host.config.get("Libraries", "OptiDllPath") else {
            continue;
        };
        if configured.eq_ignore_ascii_case("auto")
            || !host
                .config
                .unambiguous(&json!({"libraries":["optidllpath"]}))
        {
            continue;
        }
        if !host.supports("dxgi", "LoadReShade")
            && !host.supports(row["api"].as_str().unwrap_or("dxgi"), "LoadAsiPlugins")
        {
            continue;
        }
        let root = resolve(&bin.join(configured));
        if key(&root) != key(bin) {
            private.push(root.clone());
        }
        private.push(root.join("streamline"));
        dirs.insert(bin);
    }
    private
}

pub fn host_info(exe: &Value) -> Value {
    let path = Path::new(exe["path"].as_str().unwrap_or_default());
    let bin = parent(path);
    let root = bin.join("OptiScaler.ini").exists();
    let config = root || bin.join("OptiScaler/OptiScaler.ini").exists();
    let host = if root && exe["bitness"] == 64 {
        Host::read(path)
    } else {
        None
    };
    let xe = host.as_ref().and_then(Host::xemfg).unwrap_or_default();
    json!({
        "steamMiles":steam::miles(path), "hasOptiScalerConfig":config,
        "xeMfgOptiHost":xe["support"],"xeMfgHostCurrent":xe["paired"] == true,
        "optiFgHost": xe.is_null() && host.as_ref().and_then(Host::optifg).is_some()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_ambiguous_host_settings_but_allows_unrelated_sections() {
        let keys = &HOSTS["xemfg"]["keys"];
        let config =
            Config::parse("[Libraries]\r\nOptiDllPath = auto\r\n[User]\nSky=1\n[User]\nSky=2")
                .unwrap();
        assert!(config.unambiguous(keys));
        assert_eq!(config.get("libraries", "optidllpath"), Some("auto"));
        let duplicate = Config::parse("[Libraries]\nOptiDllPath=auto\nOPTIDLLPATH=custom").unwrap();
        assert!(!duplicate.unambiguous(keys));
        assert!(Config::parse("[Libraries] ; comment\nX=1").is_none());
        assert!(Config::parse("[Libraries]\nX=bad\0").is_none());
        let excluded = Config::parse(
            "[ProcessFilter]\nProcessExclusionList=game.exe|app.exe\n[FakeNvApi]\nForceXeLL=true",
        )
        .unwrap();
        assert!(!excluded.accepts(Path::new("Game.EXE"), false));
        assert!(excluded.accepts(Path::new("Other.exe"), false));
        assert!(!excluded.accepts(Path::new("Other.exe"), true));
    }
}
