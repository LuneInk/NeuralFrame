//! Seed only available files. A local view and a library snapshot are
//! independent copies. A stamp hit requires both sets to be unchanged.
use super::*;
use crate::{hardware::models, library::inspection::stamp};
use std::{collections::HashMap, sync::atomic::AtomicBool};
static INITIALIZING: Mutex<()> = Mutex::new(());

pub fn pack(id: &str) -> Option<&'static Value> {
    rows(&runtime::catalog()["packs"])
        .iter()
        .find(|p| p["id"] == id)
}
fn tail(rel: &str) -> &str {
    rel.rsplit(['/', '\\']).next().unwrap_or_default()
}
fn spec(component: &str, version: &str, files: &Value) -> Value {
    json!({"component":component,"version":version,"files":files,"source":"已适配组件缓存","trustedAdapter":true})
}

impl Library {
    pub fn builtins(&self) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        // Resolve filenames from the packaged catalog instead of a second path list.
        for id in [
            "encore",
            "sr-baseline",
            "fg-baseline",
            "sr-modern",
            "fg-modern",
            "rr-baseline",
            "xemfg-intel",
            "rr-modern",
            "nr-3108",
            "renodx-nr",
            "renodx-multipass",
            "mfg-renodx",
            "mfg-universal",
            "mfg-optiscaler-170",
            "feeder",
            "reshade",
            "localization",
        ] {
            let p = pack(id).context("无效的组件清单")?;
            let component = text(&p["component"]);
            let definition = &definitions()[component];
            let names = rows(&definition["files"]);
            let root = if id == "localization" {
                &self.bundled
            } else {
                &self.payload
            };
            let sources: &[&str] = if id == "feeder" {
                &["feeder/", "enhanced/feeder-1.19.0/"]
            } else {
                &[""]
            };
            for prefix in sources {
                let mut files = json!({});
                let mut current = true;
                for f in rows(&p["files"]) {
                    let rel = text(&f["path"]);
                    let name = tail(rel);
                    if !rel.starts_with(prefix) || id == "renodx-nr" && rel.contains('/') {
                        continue;
                    }
                    let path = safe(root, rel)?;
                    if !path.is_file() {
                        continue;
                    }
                    if id == "localization" {
                        let sha = storage::sha256(&path)?;
                        if name == "winmm.dll" {
                            let version = if f["sha256"] == sha {
                                "2.3.1-nf.1"
                            } else if sha
                                == "d46783325e8c834bad740e1dc4b0296caabb9d193a9203905b2f52308c5660fa"
                            {
                                "bb72b7c"
                            } else {
                                "local"
                            };
                            out.push(spec("preloader", version, &json!({(name):path})));
                            continue;
                        }
                        current &= f["sha256"] == sha;
                    }
                    if names.iter().any(|n| n == name)
                        || id == "encore" && name == "THIRD-PARTY-NOTICES.md"
                    {
                        files[name] = json!(path)
                    }
                }
                if names.iter().any(|name| files[text(name)].is_null()) {
                    continue;
                }
                let mut version = text(&p["version"]).to_owned();
                match component {
                    "encore" | "mfg-universal" => {
                        let bin = Path::new(text(&files[text(&names[0])]));
                        let meta = engine_info(component, &storage::sha256(bin)?);
                        version = meta["version"].as_str().unwrap_or("local").to_owned();
                    }
                    "dlss-nr" => version = "310.8.SF-v2".into(),
                    "feeder" => {
                        version = if *prefix == "feeder/" {
                            "1.17.0"
                        } else {
                            "1.19.0"
                        }
                        .into()
                    }
                    "localization" if !current => version = "local".into(),
                    _ => (),
                }
                out.push(spec(component, &version, &files));
            }
        }
        let file = safe(&self.overlay, "dlss5-lab-overlay.addon64")?;
        if file.is_file() {
            out.push(spec(
                "overlay",
                "zh1.10",
                &json!({"dlss5-lab-overlay.addon64":file}),
            ))
        }
        Ok(out)
    }
    pub fn stamp(&self, p: &Value) -> Option<String> {
        let dir = self.directory(p).ok()?;
        let mut values = Vec::new();
        for f in rows(&p["files"]) {
            let rel = text(&f["rel"]);
            let file = safe(&dir, rel).ok()?;
            if file.symlink_metadata().ok()?.len() != f["size"].as_u64()? {
                return None;
            }
            values.push(json!([rel, f["sha256"], stamp(&file)?]));
        }
        Some(hash(json!(values).to_string()))
    }
    pub fn initialize(&self) -> Result<Vec<String>> {
        let _guard = INITIALIZING.lock().map_err(|_| anyhow!("组件目录正忙"))?;
        let marker = safe(&self.root, "seed.json")?;
        let previous = read_json(&marker, Value::Null).unwrap_or_default();
        let mut seed = if previous.is_object() {
            previous.clone()
        } else {
            json!({})
        };
        let catalog = self.catalog()?;
        let existing = rows(&catalog["packages"])
            .iter()
            .map(|p| (text(&p["id"]), p))
            .collect::<HashMap<_, _>>();
        let hit = |old: &Value, key: &Value, builtin: bool| {
            if key.is_null() || old["stamp"] != *key || old["localStamp"].is_null() {
                return false;
            }
            existing.get(text(&old["id"])).is_some_and(|p| {
                (if builtin {
                    p["trustedAdapter"] == true
                } else {
                    p["component"] == "dlss-nr"
                }) && self.stamp(p).is_some_and(|s| s == old["localStamp"])
            })
        };
        let mut warnings = Vec::new();
        let stop = AtomicBool::new(false);
        for spec in self.builtins()? {
            let key = format!("{}{}", text(&spec["component"]), text(&spec["version"]));
            let values = entries(&spec["files"])
                .map(|(name, path)| Some(json!([name, path, stamp(Path::new(text(path)))?])))
                .collect::<Option<Vec<_>>>();
            let fingerprint = json!(values.map(|v| hash(json!(v).to_string())));
            if hit(&seed[&key], &fingerprint, true) {
                continue;
            }
            let p = match self.import_package(&spec, &stop) {
                Ok(p) => p,
                Err(e) if e.to_string().starts_with("请重新导入") => {
                    warnings.push(e.to_string());
                    continue;
                }
                Err(e) => return Err(e),
            };
            seed[key] = json!({"stamp":fingerprint,"id":p["id"],"localStamp":self.stamp(&p)});
        }
        for warning in crate::profile::migration_warnings(&self.profile) {
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
        match models::index(&self.profile) {
            Ok(models) => {
                let mut migrated = json!({});
                for model in models {
                    let path = Path::new(text(&model["filePath"]));
                    if !path.is_absolute() {
                        let msg = "旧模型索引含无效路径。".to_string();
                        if !warnings.contains(&msg) {
                            warnings.push(msg)
                        }
                        continue;
                    }
                    let key = hash(path_key(path));
                    let previous = &seed["legacyModels"][&key];
                    let id = json!(stamp(path));
                    if hit(previous, &id, false) {
                        migrated[key] = previous.clone();
                        continue;
                    }
                    let spec = json!({"component":"dlss-nr","version":model["version"],"files":{"nvngx_dlssnr.dll":path},"source":"从旧模型库迁入"});
                    match self.import_package(&spec, &stop) {
                        Ok(p) => {
                            migrated[key] =
                                json!({"stamp":id,"id":p["id"],"localStamp":self.stamp(&p)})
                        }
                        Err(_) => warnings.push(format!("旧模型未迁入：{}", path.display())),
                    }
                }
                seed["legacyModels"] = migrated
            }
            Err(_) if warnings.is_empty() => {
                warnings.push("旧模型索引无法读取，可从原 DLL 重新导入。".into())
            }
            _ => (),
        }
        for p in rows(&catalog["packages"])
            .iter()
            .filter(|p| p["component"] == "dlss-nr")
        {
            if let Some(f) = rows(&p["files"])
                .iter()
                .find(|f| f["rel"] == "nvngx_dlssnr.dll" && !f["architectures"].is_array())
            {
                let source = safe(&self.directory(p)?, "nvngx_dlssnr.dll")?;
                let identity = models::inspect(&source, false);
                if identity["valid"] == true && identity["sha256"] == f["sha256"] {
                    let mut spec = p.clone();
                    spec["files"] = json!({"nvngx_dlssnr.dll":source});
                    self.import_package(&spec, &stop)?;
                }
            }
        }
        if seed != previous {
            write_json(&marker, &seed)?
        }
        Ok(warnings)
    }
}
