//! Group runtimes by installation scope, then by architecture. A DLL owned
//! by a sibling executable must not enable a route on the currently selected game.
use super::{
    Cache, Candidate, HashMap, HashSet, Inventory, Path, Runtime, Summary, Value, Version,
    basename, directory, json, key, parent, read_text,
    runtime::{self, Kind},
};

fn file_key(rel: &str) -> String {
    rel.replace('\\', "/").to_lowercase()
}

fn managed_files(manifest: &Value) -> HashSet<String> {
    let replaced: HashSet<_> = manifest["replaced"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["rel"].as_str().map(file_key))
        .collect();
    manifest["added"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(file_key))
        .filter(|name| !replaced.contains(name))
        .collect()
}

pub(crate) fn installed_proxy(manifest: &Value) -> Option<&'static str> {
    let name = manifest["reshade"]["file"].as_str()?;
    let slot = match name.to_ascii_lowercase().as_str() {
        "dxgi.dll" => "dxgi",
        "d3d11.dll" => "d3d11",
        _ => return None,
    };
    if manifest["reshade"]["installedByUs"] != true {
        let rel = parent(Path::new(manifest["game"]["exe"].as_str()?)).join(name);
        let matches = |item: &Value| {
            item.as_str()
                .is_some_and(|s| key(&rel) == key(Path::new(s)))
        };
        if !manifest["added"].as_array()?.iter().any(matches)
            || manifest["replaced"]
                .as_array()?
                .iter()
                .any(|item| matches(&item["rel"]))
        {
            return None;
        }
    }
    Some(slot)
}

pub(super) fn install(manifest: &Value) -> Value {
    if manifest.is_null() {
        return Value::Null;
    }
    let game = &manifest["game"];
    let route = manifest["route"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(if game["bitness"] == 32 {
            "feeder"
        } else {
            "native"
        });
    let managed = managed_files(manifest);
    let added: Vec<_> = manifest["added"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|item| managed.contains(&file_key(item)))
        .collect();
    let mut install = json!({"route":route, "added":added, "previousReShadeRoute":manifest["previousReShadeRoute"],
        "vulkanLayer":manifest["vulkanLayer"],"optiscaler":if route=="optiscaler" { &manifest["optiscaler"] } else { &Value::Null }});
    for field in ["api", "apiLabel", "exe"] {
        if let Some(value) = game.get(field) {
            install[field] = value.clone();
        }
    }
    if let Some(proxy) = installed_proxy(manifest) {
        install["reshadeProxy"] = json!(proxy);
    }
    install
}

struct Scopes<'a> {
    root: &'a Path,
    dirs: HashSet<&'a Path>,
    ancestors: HashSet<&'a Path>,
}

impl<'a> Scopes<'a> {
    fn new(root: &'a Path, all: impl Iterator<Item = &'a Candidate>) -> Self {
        let dirs: HashSet<_> = all.map(|item| parent(&item.path)).collect();
        let ancestors = dirs.iter().flat_map(|dir| dir.ancestors()).collect();
        Self {
            root,
            dirs,
            ancestors,
        }
    }

    fn belongs(&self, file: &Path, target: &Path) -> bool {
        if self.dirs.len() < 2 {
            return true;
        }
        let dir = parent(file);
        if self.dirs.contains(dir) {
            return dir == target;
        }
        // Unreal Engine/Plugins serves its sibling project as well, even if
        // the Engine/Binaries tree happens to have its own executable.
        for path in dir.ancestors().take_while(|&p| p != self.root) {
            if basename(path).eq_ignore_ascii_case("plugins")
                && parent(path) != self.root
                && basename(parent(path)).eq_ignore_ascii_case("engine")
            {
                return target.starts_with(parent(parent(path)));
            }
        }
        dir.ancestors()
            .find(|path| self.ancestors.contains(path))
            .is_none_or(|path| target.starts_with(path))
    }
}

#[derive(Default)]
struct Local<'a> {
    dlss: Vec<&'a Runtime>,
    streamline: Vec<&'a Runtime>,
    upscalers: Vec<&'a Runtime>,
}

pub(in crate::library) fn upscaler(name: &str) -> bool {
    if !name
        .strip_suffix(".dll")
        .is_some_and(|stem| stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    {
        return false;
    }
    if let Some(suffix) = name.strip_prefix("ffx_fsr2") {
        return !["_api_dx12.", "_api_dx12_", "_api_vk.", "_api_vk_"]
            .iter()
            .any(|s| suffix.starts_with(s));
    }
    matches!(
        name,
        "libxess.dll"
            | "libxess_dx11.dll"
            | "ffx_fsr3_x64.dll"
            | "amd_fidelityfx_dx12.dll"
            | "amd_fidelityfx_vk.dll"
    ) || name.starts_with("ffx_fsr3upscaler")
        || name.starts_with("amd_fidelityfx_upscaler")
}

pub(in crate::library) fn fsr_fg(name: &str) -> bool {
    if !name
        .strip_suffix(".dll")
        .is_some_and(|stem| stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    {
        return false;
    }
    if let Some(suffix) = name.strip_prefix("ffx_fsr3frameinterpolation") {
        return !suffix.starts_with("swapchain") && !suffix.starts_with("_swapchain");
    }
    matches!(
        name,
        "amd_fidelityfx_framegeneration_dx12.dll" | "amd_fidelityfx_framegeneration_vk.dll"
    )
}

fn unique<'a>(items: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = HashSet::new();
    items.filter(|s| seen.insert(*s)).collect()
}

impl<'a> Local<'a> {
    fn new(runtimes: &'a [Runtime], scopes: &Scopes, dir: &Path) -> Self {
        let mut local = Self::default();
        for row in runtimes.iter().filter(|row| scopes.belongs(&row.path, dir)) {
            match row.kind {
                Kind::Dlss => local.dlss.push(row),
                Kind::Streamline => local.streamline.push(row),
                Kind::Upscaler => local.upscalers.push(row),
            }
        }
        local
    }

    fn primary(&self, chosen: Option<&Candidate>) -> Option<&Runtime> {
        let score = |file: &Runtime| {
            let mut score: i64 = if file.version.is_some() { 10000 } else { 0 };
            if let Some(exe) = chosen {
                score += 2000;
                let win = format!("win{}", exe.bits);
                if file.rel.iter().any(|s| s.eq_ignore_ascii_case(&win)) {
                    score += 500;
                }
                let left = key(parent(&file.path));
                let right = key(parent(&exe.path));
                let common = left.iter().zip(&right).take_while(|(a, b)| a == b).count();
                score -= (left.iter().count() + right.iter().count() - 2 * common) as i64;
            }
            score
        };
        self.dlss
            .iter()
            .copied()
            .filter(|item| {
                item.lower == "nvngx_dlss.dll"
                    && !item.flag("featureMismatch")
                    && item.bitness.is_some()
                    && chosen.is_none_or(|exe| item.bitness == Some(exe.bits))
            })
            .max_by(|a, b| score(a).cmp(&score(b)).then_with(|| b.rel.cmp(&a.rel)))
    }

    fn sm86_kinds(&self) -> Vec<&'static str> {
        let native = |item: &&&Runtime| {
            !item.managed && !item.flag("featureMismatch") && item.bitness == Some(64)
        };
        let mut kinds = Vec::new();
        for (name, role) in [
            ("nvngx_dlss.dll", "sr"),
            ("nvngx_dlssd.dll", "rr"),
            ("nvngx_dlssg.dll", "fg"),
        ] {
            if self.dlss.iter().filter(native).any(|item| {
                item.lower == name
                    && item.version.as_ref().is_some_and(|v| !v.starts_with("1."))
                    && (item.input("xeMfgNgxDx12") == Some(role)
                        || item.input("xeMfgNgxVk") == Some(role))
            }) {
                kinds.push(role);
            }
        }
        let stream = self.streamline.iter().filter(native);
        let folders: HashSet<_> = stream
            .clone()
            .filter(|item| {
                matches!(
                    item.lower.as_str(),
                    "sl.dlss.dll" | "sl.dlss_g.dll" | "sl.dlss_d.dll" | "sl.common.dll"
                )
            })
            .map(|item| parent(&item.rel))
            .collect();
        if stream.into_iter().any(|item| {
            folders.contains(parent(&item.rel))
                && !matches!(item.lower.as_str(), "sl.dlss_nr.dll" | "sl.latewarp.dll")
                && item.version.as_ref().is_some_and(|v| {
                    v.split('.').next().and_then(|n| n.parse::<u32>().ok()) == Some(2)
                })
        }) {
            kinds.push("streamline");
        }
        kinds
    }

    fn capabilities(&self, bits: u32) -> Value {
        let native = |item: &&&Runtime| {
            !item.managed && !item.flag("featureMismatch") && item.bitness == Some(bits)
        };
        let game = |item: &&&Runtime| bits == 64 && !item.managed;
        let ngx = self.dlss.iter().chain(&self.streamline);
        let has_ngx = |api, role| {
            ngx.clone()
                .filter(game)
                .any(|item| item.input(api) == Some(role))
        };
        let dlss_fg = ngx
            .clone()
            .filter(native)
            .any(|item| matches!(item.lower.as_str(), "nvngx_dlssg.dll" | "sl.dlss_g.dll"));
        let upscalers = self.upscalers.iter().filter(native);
        let fsr = upscalers.clone().any(|item| fsr_fg(&item.lower));
        let xess = upscalers.clone().any(|item| item.lower == "libxess_fg.dll");
        let combined = upscalers.clone().any(|item| {
            matches!(
                item.lower.as_str(),
                "ffx_fsr3_x64.dll" | "amd_fidelityfx_dx12.dll" | "amd_fidelityfx_vk.dll"
            )
        });
        let opti = unique(
            self.dlss
                .iter()
                .chain(&self.upscalers)
                .filter(game)
                .filter_map(|item| item.input("optiFgDx12Input")),
        );
        let classic = unique(
            self.upscalers
                .iter()
                .filter(game)
                .filter_map(|item| item.input("classicFgInput")),
        );
        let vk = unique(
            self.upscalers
                .iter()
                .filter(game)
                .filter(|item| item.flag("xeMfgVkInput"))
                .map(|item| {
                    if item.lower.starts_with("libxess") {
                        "xess"
                    } else {
                        "ffx"
                    }
                }),
        );
        let providers: Vec<_> = self
            .dlss
            .iter()
            .filter(|item| item.lower == "nvngx_dlssg.dll")
            .map(|item| &item.path)
            .collect();
        json!({
            "sm86NativeKinds": self.sm86_kinds(),
            "hasNativeDlss": self.dlss.iter().filter(native).any(|item| item.lower == "nvngx_dlss.dll" &&
                !item.version.as_ref().is_some_and(|v| v.starts_with("1."))),
            "hasNativeUpscaler": upscalers.clone().any(|item| upscaler(&item.lower)),
            "hasXeMfgDx12Upscaler": upscalers.clone().any(|item| item.flag("xeMfgDx12Input")),
            "hasOptiFgDx12Upscaler": !opti.is_empty(), "optiFgInputs": opti,
            "hasGameStreamlineFg": ngx.clone().filter(game).any(|item| item.lower == "sl.dlss_g.dll" && item.input("xeMfgNgxDx12") == Some("fg")),
            "classicFgInputs":classic, "classicVkUpscalerInputs":vk, "gameDlssgProviders":providers,
            "hasXeMfgDlssSrDx12": has_ngx("xeMfgNgxDx12", "sr"), "hasXeMfgDlssSrVk": has_ngx("xeMfgNgxVk", "sr"),
            "hasXeMfgDlssRrDx12": has_ngx("xeMfgNgxDx12", "rr"), "hasXeMfgDlssRrVk": has_ngx("xeMfgNgxVk", "rr"),
            "hasXeMfgDlssFgDx12": has_ngx("xeMfgNgxDx12", "fg"),
            "hasXeMfgVkUpscaler": upscalers.clone().any(|item| item.flag("xeMfgVkInput")),
            "hasNativeFg": dlss_fg || fsr || xess || combined,
            "hasNativeDlssFg": dlss_fg, "nativeFsrFg":fsr, "nativeXessFg":xess,
        })
    }
}

fn reshade(dir: &Path, index: Option<&Summary>, cache: &mut Cache) -> Value {
    let fallback;
    let index = if let Some(index) = index {
        index
    } else {
        fallback = Summary::new(&directory::game_entries(dir).unwrap_or_default().files);
        &fallback
    };
    let actual = |name: &str| {
        index
            .dlls
            .iter()
            .find(|s| s.eq_ignore_ascii_case(name))
            .cloned()
            .unwrap_or_else(|| name.to_owned())
    };
    let mut names = [
        "dxgi.dll",
        "d3d12.dll",
        "d3d11.dll",
        "d3d9.dll",
        "opengl32.dll",
        "dinput8.dll",
    ]
    .map(actual)
    .to_vec();
    names.extend(index.asi.clone());
    names.extend(["ReShade32.dll", "ReShade64.dll"].map(actual));
    for name in names {
        let file = dir.join(&name);
        let version = Version::open(&file);
        if !version.mentions("ReShade") {
            continue;
        }
        let kind = match name.to_ascii_lowercase().as_str() {
            "reshade32.dll" | "reshade64.dll" => "preloader",
            s if s.ends_with(".asi") => "asi",
            _ => "proxy",
        };
        return json!({"installed":true,"file":name,"kind":kind,"version":version.number(),
            "addonSupport":!cache.markers(&file,&["Searching for add-ons"]).is_empty()});
    }
    json!({"installed":false,"file":null,"kind":null,"version":null,"addonSupport":false})
}

impl Inventory {
    fn retain_target(&mut self, requested: &Path) -> Option<usize> {
        let requested = key(requested);
        if let Some(index) = self
            .candidates
            .iter()
            .position(|exe| key(&exe.path) == requested)
        {
            return Some(index);
        }
        let index = self
            .hidden
            .iter()
            .position(|exe| key(&exe.path) == requested)?;
        self.candidates.push(self.hidden.remove(index));
        Some(self.candidates.len() - 1)
    }

    pub(super) fn targets(
        mut self,
        preferred: Option<&Path>,
        empty_reason: Option<&'static str>,
    ) -> Value {
        let active = self.root.join(r"_DLSS5_Backup\manifest.json");
        let manifest: Value = read_text(&active)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut installed = None;
        if manifest["version"] == 1
            && manifest["added"].is_array()
            && manifest["replaced"].is_array()
            && let Some(path) = manifest["game"]["exe"].as_str().map(Path::new)
            && !path.has_root()
        {
            installed = self.retain_target(&self.root.join(path));
        }
        runtime::mark_managed(&mut self.runtimes, &managed_files(&manifest));
        let selected = preferred
            .filter(|p| !p.as_os_str().is_empty())
            .and_then(|p| self.retain_target(p))
            .or(installed)
            .or_else(|| (!self.candidates.is_empty()).then_some(0));
        let chosen = selected.map(|idx| &self.candidates[idx]);
        let dir = chosen.map_or(self.root.as_path(), |exe| parent(&exe.path));
        let scopes = Scopes::new(&self.root, self.candidates.iter().chain(&self.hidden));
        let local = Local::new(&self.runtimes, &scopes, dir);
        let mut capabilities = HashMap::new();
        let mut rows = vec![];
        for exe in &self.candidates {
            let here = parent(&exe.path);
            let features = capabilities.entry((here, exe.bits)).or_insert_with(|| {
                if here == dir {
                    local.capabilities(exe.bits)
                } else {
                    Local::new(&self.runtimes, &scopes, here).capabilities(exe.bits)
                }
            });
            let mut row = exe.json();
            let host = super::host_info(&row);
            row.as_object_mut()
                .unwrap()
                .extend(host.as_object().unwrap().clone());
            row.as_object_mut()
                .unwrap()
                .extend(features.as_object().unwrap().clone());
            rows.push(row);
        }
        let addon = self
            .addons
            .iter()
            .rev()
            .find(|file| scopes.belongs(file, dir))
            .and_then(|file| file.strip_prefix(&self.root).ok());
        let mut hook = reshade(dir, self.summaries.get(dir), &mut self.cache);
        if hook["installed"] == false
            && selected.is_some()
            && selected == installed
            && manifest["vulkanLayer"]["manifest"]
                .as_str()
                .is_some_and(|s| Path::new(s).exists())
        {
            hook = json!({"installed":true,"file":"Vulkan layer","kind":"vulkan-layer","version":"6.8.0","addonSupport":true});
        }
        json!({
            "gameDir":self.root,"gameName":basename(&self.root),"exeCandidates":rows,"chosenIndex":selected,"installedIndex":installed,
            "dlssFiles":local.dlss,"primaryDlss":local.primary(chosen),"streamlineFiles":local.streamline,"upscalerFiles":local.upscalers,
            "addonPresent":addon,"emptyReason":empty_reason,"reshade":hook,
            "manifest":manifest,"hasBackup":active.exists(),"cacheEntries":self.cache.updates
        })
    }
}
