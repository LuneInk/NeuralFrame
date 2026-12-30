//! Physical scan of one game. The first phase reads PE evidence without
//! loading executable code. The second applies exclusions for private hosts,
//! ranks candidate binaries, and scopes features to each candidate installation.
mod cache;
pub mod hosts;
pub use hosts::{host_info, private_runtime_folders};
pub(super) mod renderer;
mod runtime;
mod selection;
pub mod source;
pub use source::{bundled_dlss_version, find_source_addon, scan_source};
pub(crate) mod targets;

use super::{basename, key, read_text, resolve, version, version::Version};
use crate::{directory, pe::Pe, storage};
use cache::Cache;
pub(crate) use cache::{stamp, stamp_with_time};
use regex::Regex;
use renderer::{Api, Detection};
use runtime::Runtime;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Deserialize)]
struct Rules {
    skip: HashSet<String>,
    utilities: HashSet<String>,
    emulators: Vec<Emulator>,
}

#[derive(Deserialize)]
struct Emulator {
    key: String,
    name: String,
    system: String,
    exes: Vec<String>,
    apis: Vec<String>,
    hint: String,
}

static RULES: LazyLock<Rules> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../../../src/core/scan-rules.json"))
        .expect("Bundled scan rules must match the scanner")
});

fn parent(file: &Path) -> &Path {
    file.parent().unwrap_or(file)
}

fn reporter(name: &str) -> bool {
    name.eq_ignore_ascii_case("crs-handler.exe") || name.eq_ignore_ascii_case("crs-video.exe")
}

fn ignored_exe(name: &str) -> bool {
    static IGNORED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(unins|setup|install|vcredist|vc_redist|dxsetup|dxwebsetup|oalinst|uninstall|crashreport|crashhandler|bugreport|testapp|easyanticheat|eac|battleye|be_service|launcher|activation|patch|update|revupdat|dotnetfx|touchup|rapidcrc|autorun|autoplay|quicksfv|readme|config|benchmark|report|helper|service|cleanup|modorganizer|redlauncher|skse[0-9]*_loader|hlds(?-u:\b)|hltv(?-u:\b)|srcds(?-u:\b)|steamerrorreporter|dgvoodoocpl|reshade_setup|steamclient_loader|smartsteamloader|epic_emu_launcher|language_?changer|language_?selector)"
    ).unwrap()
    });
    static DOTNET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^(?:windowsdesktop-runtime|dotnet-(?:runtime|sdk))-[0-9.]+(?:-[a-z0-9_.]+)*-win-(?:x64|x86|arm64)\.exe$"
    ).unwrap()
    });
    RULES.utilities.contains(name)
        || reporter(name)
        || IGNORED.is_match(name)
        || DOTNET.is_match(name)
}

fn declarations(root: &Path, rows: &directory::Listing) -> Vec<Declaration> {
    static EXE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<Executable(?-u:\b)([^>]*)>").unwrap());
    static ATTR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"([a-zA-Z0-9_:.-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap()
    });
    let mut configs = vec![];
    if let Some(file) = rows
        .files
        .iter()
        .find(|s| s.eq_ignore_ascii_case("MicrosoftGame.config"))
    {
        configs.push(root.join(file));
    }
    if let Some(folder) = rows
        .folders
        .iter()
        .find(|s| s.eq_ignore_ascii_case("content"))
    {
        // Avoid enumerating an Unreal asset tree just to probe the known file.
        configs.push(root.join(folder).join("MicrosoftGame.config"));
    }
    let mut out = vec![];
    let abs = resolve(root);
    for config in configs {
        let Ok(relative) = config.strip_prefix(root) else {
            continue;
        };
        if storage::checked_child(&abs, &relative.to_string_lossy()).is_err() {
            continue;
        }
        let Some(text) = read_text(&config) else {
            continue;
        };
        for entry in EXE.captures_iter(&text) {
            let mut attrs = HashMap::new();
            for pair in ATTR.captures_iter(&entry[1]) {
                if let Some(value) = pair.get(2).or_else(|| pair.get(3)) {
                    attrs.insert(pair[1].to_ascii_lowercase(), value.as_str());
                }
            }
            let Some(target) = attrs.get("name") else {
                continue;
            };
            if !target.to_ascii_lowercase().ends_with(".exe")
                || basename(Path::new(target)).eq_ignore_ascii_case("gamelaunchhelper.exe")
            {
                continue;
            }
            let path = resolve(&parent(&config).join(target));
            let Ok(relative) = path.strip_prefix(&abs) else {
                continue;
            };
            if storage::checked_child(&abs, &relative.to_string_lossy()).is_err() {
                continue;
            }
            let arch = attrs
                .get("architecture")
                .copied()
                .unwrap_or_default()
                .to_ascii_lowercase();
            out.push(Declaration {
                config: config.clone(),
                rel: relative.to_owned(),
                path,
                id: attrs
                    .get("id")
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string()),
                arm64: arch == "arm64",
                bits: match arch.as_str() {
                    "x64" => Some(64),
                    "x86" => Some(32),
                    _ => None,
                },
            });
        }
    }
    out
}

struct Declaration {
    config: PathBuf,
    path: PathBuf,
    rel: PathBuf,
    id: Option<String>,
    arm64: bool,
    bits: Option<u32>,
}

#[derive(Clone)]
struct Candidate {
    path: PathBuf,
    rel: PathBuf,
    name: String,
    size: u64,
    depth: usize,
    bits: u32,
    api: Option<Api>,
    choices: Vec<Api>,
    via: String,
    dynamic: bool,
    emulator: Option<Value>,
    declared: bool,
    xbox: Option<Value>,
    role: i32,
}

impl Candidate {
    fn new(root: &Path, path: PathBuf, size: u64, bits: u32) -> Self {
        let rel = path.strip_prefix(root).unwrap_or(&path).to_owned();
        let role = selection::role(&rel);
        let depth = rel.components().count().saturating_sub(1);
        Self {
            name: basename(&path).to_owned(),
            rel,
            path,
            size,
            depth,
            bits,
            role,
            api: None,
            choices: vec![],
            via: "undetected".into(),
            dynamic: true,
            emulator: None,
            declared: false,
            xbox: None,
        }
    }

    fn apply(&mut self, found: Detection, dlls: &[String], cache: &mut Cache) {
        self.dynamic = found.via != "imports";
        let wrapped = self.choices.is_empty()
            && renderer::wrapped(parent(&self.path), self.bits, found.api, cache, dlls);
        if wrapped {
            self.api = Some(Api::Vulkan);
            self.via = "vulkan-wrapper".into();
            self.choices = vec![Api::Vulkan, found.api];
        } else {
            self.api = Some(found.api);
            self.via = found.via;
            if self.choices.is_empty() {
                self.choices.push(found.api);
            }
        }
    }

    fn read(root: &Path, path: PathBuf, dlls: &[String], cache: &mut Cache) -> Option<Self> {
        let size = fs::metadata(&path).ok()?.len();
        let mut pe = Pe::open(&path).ok()??;
        let bits = pe.bitness(false, true)?;
        let mut exe = Self::new(root, path, size, bits);
        let name = exe.name.to_ascii_lowercase();
        let mut emulator = RULES
            .emulators
            .iter()
            .find(|profile| profile.exes.contains(&name));
        let mut observed = None;
        if let Some(profile) = emulator
            && profile.key == "play"
            && !Version::read(&mut pe).mentions("Play!")
        {
            observed = renderer::detect(&exe.path, Some(&mut pe), cache, dlls);
            if observed
                .as_ref()
                .is_some_and(|e| !profile.apis.iter().any(|s| s == e.api.code()))
            {
                emulator = None;
            }
        }
        let detected = if let Some(profile) = emulator {
            exe.emulator = Some(
                json!({"key":profile.key,"name":profile.name,"system":profile.system,"hint":profile.hint}),
            );
            exe.choices = profile
                .apis
                .iter()
                .filter_map(|s| Api::from_emulator(s))
                .collect();
            Some(Detection::new(*exe.choices.first()?, "emulator-profile"))
        } else if name == "rdr2.exe" {
            exe.choices = vec![Api::Dx12, Api::Vulkan];
            Some(Detection::new(renderer::rdr2(), "game-profile"))
        } else {
            observed.or_else(|| renderer::detect(&exe.path, Some(&mut pe), cache, dlls))
        };
        if let Some(found) = detected {
            exe.apply(found, dlls, cache);
        }
        Some(exe)
    }

    fn json(&self) -> Value {
        let mut row = json!({
            "path":self.path,"rel":self.rel,"name":self.name,"size":self.size,
            "depth":self.depth,"api":self.api.map(Api::code),"apiLabel":self.api.map(Api::label),
            "via":self.via,"dynamic":self.dynamic,"dx12":self.api==Some(Api::Dx12),"bitness":self.bits
        });
        if self.declared {
            row["declared"] = Value::Bool(true);
        }
        if let Some(extra) = &self.xbox {
            if let Some(fields) = extra.as_object() {
                row.as_object_mut().unwrap().extend(fields.clone());
            }
        } else {
            row["apiChoices"] = self.choices.iter().map(|api| api.choice()).collect();
            if self.via != "pbz-layout" {
                row["emulator"] = self.emulator.clone().unwrap_or_default();
            }
        }
        row
    }
}

#[derive(Default)]
struct Summary {
    dlls: Vec<String>,
    asi: Vec<String>,
    exe: bool,
    packed: bool,
}

impl Summary {
    fn new(files: &[String]) -> Self {
        static ARCHIVE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\.(bin|rar|iso|zip|part[0-9]+)$").unwrap());
        let mut result = Self::default();
        let mut setup = false;
        let mut archive = false;
        for name in files {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".dll") {
                result.dlls.push(name.clone());
            } else if lower.ends_with(".asi") {
                result.asi.push(name.clone());
            } else if lower.ends_with(".exe") {
                result.exe = true;
                setup |= lower == "setup.exe";
            } else {
                archive |= ARCHIVE.is_match(&lower);
            }
        }
        result.packed = setup && archive;
        result
    }
}

struct Inventory {
    root: PathBuf,
    summaries: HashMap<PathBuf, Summary>,
    candidates: Vec<Candidate>,
    silent: Vec<Candidate>,
    hidden: Vec<Candidate>,
    runtimes: Vec<Runtime>,
    addons: Vec<PathBuf>,
    declared: Vec<Declaration>,
    cache: Cache,
}

pub type CacheEntries = Vec<(String, cache::Entry)>;

/// Raw scan transport for the browsing worker. Deployment always supplies
/// no cache. Host checks run before ranking so private copies cannot establish
/// the presence of a game's own runtime.
pub fn snapshot(root: &Path, preferred: Option<&Path>, entries: Option<CacheEntries>) -> Value {
    let scan = Inventory::scan(root.to_owned(), entries);
    let private = private_runtime_folders(&scan.host_candidates());
    scan.finish(private, preferred)
}

/// Fresh installation read without consulting the browsing cache.
pub fn scan_game(root: &Path, preferred: Option<&Path>) -> Value {
    complete(root, snapshot(root, preferred, None))
}

/// Browsing and report generation alone use the bounded symbol cache.
/// Its I/O is best-effort. The scanner still enumerates a fresh directory
/// listing and checks file identity on every request.
pub fn browse_game(root: &Path, profile: &Path) -> Value {
    static WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let file = profile.join("inspection-symbols-v1.json");
    let read = || -> Option<CacheEntries> {
        let bytes = super::read_metadata(&file, 4 * 1024 * 1024)?;
        let mut data: Value = serde_json::from_slice(&bytes).ok()?;
        if data["schema"] != 1 {
            return None;
        }
        let mut entries: CacheEntries = serde_json::from_value(data["entries"].take()).ok()?;
        entries.drain(..entries.len().saturating_sub(512));
        Some(entries)
    };
    let mut result = snapshot(root, None, Some(read().unwrap_or_default()));
    if let Ok(updates) = serde_json::from_value::<CacheEntries>(result["cacheEntries"].take())
        && !updates.is_empty()
    {
        let _writer = WRITER.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries = read().unwrap_or_default();
        let changed: HashSet<_> = updates.iter().map(|(key, _)| key).collect();
        entries.retain(|(name, _)| !changed.contains(name));
        entries.extend(updates);
        entries.drain(..entries.len().saturating_sub(512));
        if let Ok(bytes) = serde_json::to_vec(&json!({"schema":1,"entries":entries})) {
            let _ = storage::atomic_write(&file, &bytes, true);
        }
    }
    complete(root, result)
}

fn complete(root: &Path, mut result: Value) -> Value {
    let chosen = result["chosenIndex"]
        .as_u64()
        .and_then(|n| result["exeCandidates"].get(n as usize))
        .cloned()
        .unwrap_or_default();
    if chosen.is_null() || chosen.get("emulator").is_some() {
        result["emulator"] = chosen["emulator"].clone();
    }
    result["chosen"] = chosen;
    result["install"] = targets::install(&result["manifest"]);
    if result["install"]["optiscaler"].is_object() {
        let installed = result["installedIndex"]
            .as_u64()
            .and_then(|n| result["exeCandidates"].get(n as usize));
        if let Some(path) = installed.and_then(|exe| exe["path"].as_str()) {
            if let Ok(info) =
                storage::optiscaler::inspect(root, Path::new(path), &result["manifest"])
            {
                result["install"]["optiscaler"] = info;
            }
        } else {
            result["install"]["optiscaler"]["installed"] = json!(false);
        }
    }
    if result["hasBackup"] != true {
        result["hasBackup"] = json!(
            storage::restore::has_pending_recovery(root)
                || storage::restore::recoverable_manifest(root)
                    .ok()
                    .flatten()
                    .is_some()
        );
    }
    if let Some(map) = result.as_object_mut() {
        for field in ["manifest", "chosenIndex", "installedIndex", "cacheEntries"] {
            map.remove(field);
        }
    }
    result
}

impl Inventory {
    pub fn scan(root: PathBuf, entries: Option<CacheEntries>) -> Self {
        let mut inventory = Self {
            root: root.clone(),
            summaries: HashMap::new(),
            candidates: vec![],
            silent: vec![],
            hidden: vec![],
            runtimes: vec![],
            addons: vec![],
            declared: vec![],
            cache: Cache::new(entries),
        };
        let mut content = resolve(&root)
            .components()
            .any(|s| s.as_os_str().eq_ignore_ascii_case("xboxgames"));
        let mut queue = VecDeque::from([(root, 0u8)]);
        while let Some((dir, depth)) = queue.pop_front() {
            let Ok(rows) = directory::game_entries(&dir) else {
                continue;
            };
            if depth == 0 {
                inventory.declared = declarations(&inventory.root, &rows);
                content |= !inventory.declared.is_empty();
            }
            if depth < 12 {
                for child in rows.folders {
                    let lower = child.to_lowercase();
                    if (!content && lower == "content") || RULES.skip.contains(&lower) {
                        continue;
                    }
                    queue.push_back((dir.join(child), depth + 1));
                }
            }
            let summary = Summary::new(&rows.files);
            for name in rows.files {
                let lower = name.to_lowercase();
                if lower.ends_with(".exe") {
                    if ignored_exe(&lower) {
                        continue;
                    }
                    if let Some(exe) = Candidate::read(
                        &inventory.root,
                        dir.join(name),
                        &summary.dlls,
                        &mut inventory.cache,
                    ) {
                        if exe.api.is_some() {
                            inventory.candidates.push(exe);
                        } else {
                            inventory.silent.push(exe);
                        }
                    }
                } else if lower.ends_with(".dll") {
                    if let Some(kind) = runtime::kind(&lower) {
                        inventory.runtimes.push(Runtime::read(
                            &inventory.root,
                            dir.join(name),
                            depth,
                            kind,
                            &mut inventory.cache,
                        ));
                    }
                } else if lower.ends_with(".addon")
                    || lower.ends_with(".addon64")
                    || lower.ends_with(".addon32")
                {
                    inventory.addons.push(dir.join(name));
                }
            }
            if depth == 0 || summary.exe {
                inventory.summaries.insert(dir, summary);
            }
        }
        inventory
    }

    /// Expose only the hosts requiring the launcher's OptiScaler policy.
    pub fn host_candidates(&self) -> Vec<Value> {
        self.candidates
            .iter()
            .filter(|e| parent(&e.path).join("OptiScaler.ini").exists())
            .map(|e| json!({"path":e.path,"api":e.api.map(Api::code)}))
            .collect()
    }

    pub fn finish(mut self, private_folders: Vec<PathBuf>, preferred: Option<&Path>) -> Value {
        let private: HashSet<_> = private_folders.iter().map(|p| key(p)).collect();
        if !private.is_empty() {
            self.runtimes
                .retain(|f| !private.contains(&key(parent(&f.path))));
        }
        let xbox = !self.declared.is_empty();
        self.add_declared();
        self.rank();
        let empty_reason = if self.candidates.is_empty() {
            Some(self.empty_reason(xbox))
        } else {
            None
        };
        self.targets(preferred, empty_reason)
    }

    fn add_declared(&mut self) {
        for item in std::mem::take(&mut self.declared) {
            if item.arm64 || reporter(basename(&item.path)) {
                continue;
            }
            if let Some(exe) = self
                .candidates
                .iter_mut()
                .find(|e| key(&e.path) == key(&item.path))
            {
                exe.declared = true;
                continue;
            }
            let Ok(meta) = item.path.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mut pe = Pe::open(&item.path).ok().flatten();
            let bits = pe.as_ref().and_then(|p| p.bitness(false, true));
            if bits.is_none() && pe.is_some() {
                continue;
            }
            let dlls = self
                .summaries
                .get(parent(&item.path))
                .map_or(&[][..], |s| &s.dlls);
            let found = renderer::detect(&item.path, pe.as_mut(), &mut self.cache, dlls)
                .unwrap_or_else(|| Detection::new(Api::Dx11Or12, "MicrosoftGame.config"));
            let mut exe = Candidate::new(
                &self.root,
                item.path,
                meta.len(),
                bits.or(item.bits).unwrap_or(64),
            );
            exe.rel = item.rel;
            exe.depth = exe.rel.components().count().saturating_sub(1);
            exe.role = selection::role(&exe.rel);
            exe.declared = true;
            exe.api = Some(found.api);
            exe.via = found.via;
            exe.xbox = Some(
                json!({"arm64":false,"id":item.id,"config":item.config,"encrypted":bits.is_none()}),
            );
            self.candidates.push(exe);
        }
    }
}
