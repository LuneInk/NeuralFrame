//! Release contract evidence is keyed to the exact candidate. Version strings
//! and filenames alone are never sufficient to promote a cached release.
use super::*;
use regex::Regex;
use std::collections::HashMap;
mod assessment;
pub use assessment::assess;
data!(rules, "../../../../../src/core/component-patch-rules.json");
data!(opti, "../../../../../src/core/optiscaler-0100.json");
data!(companion, "../../../../../src/core/optiscaler-0997.json");
pub const FEEDER: &[&str] = &[
    "dlss5-feed.addon32",
    "dlss5-feed.addon64",
    "host64/dlss5-feed-host64.exe",
    "reshade-shaders/Shaders/DLSS5_Feed.fx",
];
pub fn feeder_member(version: &str, rel: &str) -> Option<&'static Value> {
    let old = version == "1.17.0";
    let rel = if old && rel == FEEDER[2] {
        "dlss5-feed-host64.exe"
    } else {
        rel
    };
    let path = format!(
        "{}{}",
        if old {
            "feeder/"
        } else {
            "enhanced/feeder-1.19.0/"
        },
        rel
    );
    rows(&pack("feeder")?["files"])
        .iter()
        .find(|f| f["path"] == path)
}
pub fn valid_size(v: &Value) -> bool {
    v.as_u64()
        .is_some_and(|n| (1..=512 * 1024 * 1024).contains(&n))
}
fn patch_number(s: &str, max: usize) -> Option<u64> {
    if s.is_empty()
        || s.len() > max
        || (s.len() > 1 && s.starts_with('0'))
        || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse().ok()
}
fn pattern(s: &str) -> Option<Regex> {
    Regex::new(&format!("(?-u){s}")).ok()
}
fn runtime_offer(c: &Value, provider: &str) -> Option<Value> {
    let name = text(&c["name"]);
    let component = text(&c["component"]);
    let tag = text(&c["tag"]);
    let version_matches = |s: &str| text(&c["version"]).is_empty() || c["version"] == s;
    if let Some(plugin) = rules()["runtime"]["plugins"].get(provider) {
        let version = pattern(text(&plugin["name"]))?
            .captures(name)?
            .get(1)?
            .as_str();
        if c["component"] != plugin["component"]
            || tag != format!("{}{version}", text(&plugin["tag"]))
            || !version_matches(version)
        {
            return None;
        }
        return Some(
            json!({"runtime":true,"component":component,"version":version,"plugin":plugin["pin"],"paths":[plugin["pin"]["file"]]}),
        );
    }
    let spec = &rules()["runtime"]["ngx"][provider];
    let (version, expected, paths) = match (provider, component) {
        ("feeder", "feeder") => {
            let version = tag.strip_prefix('v')?;
            patch_number(
                version
                    .strip_prefix("1.17.")
                    .or_else(|| version.strip_prefix("1.19."))?,
                5,
            )?;
            (
                version,
                format!("DLSS5-Feeder-{version}.zip"),
                json!(FEEDER),
            )
        }
        ("intel-xefg", "xemfg-intel") => {
            let version = tag.strip_prefix('v')?;
            if patch_number(version.strip_prefix("3.0.")?, 5)? < 2 {
                return None;
            }
            (
                version,
                format!("XeSS_SDK_{version}.zip"),
                json!(
                    rows(&pack("xemfg-intel")?["files"])
                        .iter()
                        .map(|f| &f["archivePath"])
                        .collect::<Vec<_>>()
                ),
            )
        }
        _ if !spec.is_null() && spec["component"] == component => {
            let stem = text(&spec["stem"]);
            let version = tag.strip_prefix(&format!("{stem}-"))?;
            patch_number(version.strip_prefix("310.9.")?, 5)?;
            (
                version,
                format!("nvngx_{stem}_{version}.zip"),
                json!([format!("nvngx_{stem}.dll")]),
            )
        }
        _ => return None,
    };
    if name != expected || !version_matches(version) {
        return None;
    }
    let mut result = json!({"runtime":true,"component":component,"version":version,"paths":paths});
    if component == "feeder" {
        result["stackVersion"] = json!(format!("{}.0", version.rsplit_once('.')?.0));
    } else if !spec.is_null() {
        result["rule"] = spec.clone()
    } else {
        result["rule"] = json!(false)
    }
    Some(result)
}
pub fn offer(c: &Value) -> Option<Value> {
    published(c).filter(|p| p["runtime"] == true || p["newer"] == true)
}
// Baseline archives may be assessed against their contracts, but are not
// offered to the UI as a newer release.
fn published(c: &Value) -> Option<Value> {
    if ["prerelease", "stale", "withdrawn"]
        .iter()
        .any(|&k| c[k] == true)
        || !valid_size(&c["size"])
        || !digest_id(text(&c["sha256"]))
    {
        return None;
    }
    let provider = c["provider"].as_str()?;
    let repo = providers()[provider]["repo"].as_str()?;
    let tag = text(&c["tag"]);
    let name = text(&c["name"]);
    if !text(&c["repo"]).is_empty() && c["repo"] != repo
        || c["url"] != format!("https://github.com/{repo}/releases/download/{tag}/{name}")
    {
        return None;
    }
    if let Some(plan) = runtime_offer(c, provider) {
        return Some(plan);
    }
    let rule = rules()["rules"].get(provider)?;
    let list = rule
        .as_array()
        .map_or(std::slice::from_ref(rule), Vec::as_slice);
    for item in list {
        if c["component"] != item["component"] {
            continue;
        }
        let Some(caps) = pattern(text(&item["name"]))?.captures(name) else {
            continue;
        };
        let version = caps.get(1)?.as_str();
        let (branch, patch) = version.rsplit_once('.')?;
        if item["branch"] != branch {
            continue;
        }
        let n = patch_number(patch, 6)?;
        let base = item["patch"].as_u64()?;
        if n < base {
            return None;
        }
        let delta = provider == "sm86-delta";
        let grouped = providers()[provider]["releaseTag"].is_string();
        let revision = if delta {
            Some(patch_number(caps.get(2)?.as_str(), 4)?)
        } else {
            None
        };
        let hf = if delta && caps.get(3).is_some() {
            Some(patch_number(caps.get(3)?.as_str(), 4)?)
        } else {
            None
        };
        if revision == Some(0) || hf == Some(0) {
            return None;
        }
        let build = match (revision, hf) {
            (Some(r), Some(h)) => format!("{version}+rtxfg.{r}.hf{h}"),
            (Some(r), _) => format!("{version}+rtxfg.{r}"),
            _ => version.to_owned(),
        };
        let expected = if grouped {
            "payloads".into()
        } else if provider == "sm86" {
            version.to_owned()
        } else {
            format!("v{version}")
        };
        if tag != expected
            || grouped && caps.get(caps.len() - 1)?.as_str() != &text(&c["sha256"])[..12]
            || !text(&c["version"]).is_empty() && c["version"] != build
        {
            return None;
        }
        let prefix = if provider == "sm86-complete" {
            format!("dlssg-{version}")
        } else if delta {
            name.split_once("-complete-")?.0.to_owned()
        } else {
            String::new()
        };
        let mut rule = item.clone();
        rule.as_object_mut()?.remove("name");
        if let Some(v) = rule.as_object_mut()?.remove("streamlineVersion") {
            let verified = rows(&engines()["mfg-universal"]["versions"])
                .iter()
                .find(|r| r["version"] == v)?;
            rule["companions"]=json!(rows(&verified["streamlineFiles"]).iter().map(|f|json!({"key":format!("Only for games without DLSS/{}",text(&f["name"])),"dest":f["name"],"size":f["size"],"sha256":f["sha256"]})).collect::<Vec<_>>());
        }
        let newer = n > base || revision.unwrap_or_default() > 1 || hf.is_some();
        return Some(
            json!({"rule":rule,"version":build,"baseVersion":version,"prefix":prefix,"newer":newer}),
        );
    }
    None
}

pub fn member(name: &str, prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return Some(name.to_owned());
    }
    let (base, path) = name
        .strip_prefix(prefix)?
        .strip_prefix('-')?
        .split_once('/')?;
    let (folder, sha) = base.rsplit_once('-')?;
    if path.is_empty()
        || sha.len() != 12
        || !sha
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        || folder.is_empty()
        || !folder
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_-".contains(&c))
    {
        return None;
    }
    Some(format!("{folder}/{path}"))
}
pub fn expected_files(rule: &Value) -> Option<Vec<Value>> {
    if let Some(template) = rule["template"].as_str() {
        let prefix = match template {
            "sm86-043" => "dlssg-0.4.3",
            "sm86-delta-043" => "rtxfg-0.4.3-dx12-vulkan-r1",
            _ => "",
        };
        return rows(&pack(template)?["files"])
            .iter()
            .map(|f| {
                let mut expected = f.clone();
                expected["key"] = json!(member(text(&f["archivePath"]), prefix)?);
                expected["dest"] =
                    json!(text(&f["path"]).strip_prefix(&format!("enhanced/{template}/"))?);
                Some(expected)
            })
            .collect();
    }
    if rule["component"] == "optiscaler" {
        return Some(
            rows(&opti()["files"])
                .iter()
                .map(|f| {
                    let mut out = f.clone();
                    out["key"] = f["path"].clone();
                    out["dest"] = f["path"].clone();
                    out
                })
                .collect(),
        );
    }
    let mut list = vec![json!({"key":rule["host"],"dest":rule["host"]})];
    list.extend_from_slice(rows(&rule["companions"]));
    Some(list)
}
fn valid_member(m: &Value) -> bool {
    digest_id(text(&m["sha256"])) && valid_size(&m["size"]) && m["rel"].is_string()
}
pub fn describe(c: &Value, result: &Value) -> Option<Value> {
    let plan = offer(c)?;
    if let Some(issue) = result["issue"]
        .as_str()
        .filter(|s| rules()["reasons"].get(*s).is_some())
    {
        return Some(json!({"issue":issue}));
    }
    let members = result["members"].as_array()?;
    if !members.iter().all(valid_member) {
        return None;
    }
    let component = text(&c["component"]);
    let version = text(&plan["version"]);
    let mut files = Vec::new();
    if plan["runtime"] == true {
        let paths = plan["paths"].as_array()?;
        if paths.len() != members.len() {
            return None;
        }
        for (path, m) in paths.iter().zip(members) {
            if m["rel"] != *path {
                return None;
            }
            let rel = text(path);
            if let Some(stack) = plan["stackVersion"].as_str() {
                let f = feeder_member(stack, rel)?;
                if f["sha256"] != m["sha256"] || f["size"] != m["size"] {
                    return None;
                }
            } else if plan["plugin"].is_object() {
                if m["sha256"] != plan["plugin"]["sha256"] {
                    return None;
                }
            } else if !rel.ends_with(".dll")
                && rows(&pack("xemfg-intel")?["files"])
                    .iter()
                    .find(|f| f["archivePath"] == rel)?["sha256"]
                    != m["sha256"]
            {
                return None;
            }
            files.push(json!({"rel":rel.rsplit('/').next()?,"archivePath":rel,"sha256":m["sha256"],"size":m["size"]}));
        }
        let mut r = json!({"runtime":{"component":component,"version":version,"files":files}});
        if plan["stackVersion"].is_string() {
            r["runtime"]["stackVersion"] = plan["stackVersion"].clone()
        }
        return Some(r);
    }
    let rule = &plan["rule"];
    let expected = expected_files(rule)?;
    if members.len() != expected.len() {
        return None;
    }
    for (f, m) in expected.iter().zip(members) {
        if f["key"] != member(text(&m["rel"]), text(&plan["prefix"]))? {
            return None;
        }
        if f["key"] != rule["host"]
            && !(rule["template"].is_string() && f["dest"] == "dlssg_sm86/backend/sm86_backend.dll")
            && (f["sha256"].is_string() && f["sha256"] != m["sha256"]
                || f["size"].is_number() && f["size"] != m["size"])
        {
            return None;
        }
        files.push(
            json!({"path":f["dest"],"archivePath":m["rel"],"sha256":m["sha256"],"size":m["size"]}),
        );
    }
    let host = files
        .get(expected.iter().position(|f| f["key"] == rule["host"])?)?
        .clone();
    let sha = text(&c["sha256"]);
    if rule["template"].is_string() {
        let id = format!("{component}-patch-{sha}");
        let provider = text(&c["provider"]);
        let variant = match provider {
            "sm86" => "原版",
            "sm86-delta" => "Delta",
            _ => "标准版",
        };
        for f in &mut files {
            f["path"] = json!(format!("enhanced/{id}/{}", text(&f["path"])))
        }
        return Some(
            json!({"pack":{"id":id,"name":format!("Dlssg_for_sm86 {version} · {variant}"),"component":component,
            "version":version,"archiveSha256":sha,"contentId":sha,"repository":providers()[provider]["repo"],
            "sha256":sha,"size":c["size"],"url":c["url"],"bundled":false,"files":files}}),
        );
    }
    if component == "optiscaler" {
        let sl = &companion()["streamline"];
        files.extend_from_slice(rows(&sl["files"]));
        return Some(
            json!({"release":{"version":format!("{version}+nf.{sha}"),"label":format!("{version} · NR / Pre-SR / MFG"),
            "optionalUpdate":true,"optionalModel":true,"sha256":sha,"size":c["size"],"url":c["url"],"host":host,"layout":{"files":files,"streamline":sl}}}),
        );
    }
    let anchor = rule["anchor"].as_str().unwrap_or(if component == "encore" {
        "2.5.2"
    } else {
        "1.7.3"
    });
    let spec = rows(&engines()[component]["versions"])
        .iter()
        .find(|v| v["version"] == anchor)?;
    let mut engine = json!({"component":component,"version":version,"archiveSha256":sha,"sha256":host["sha256"],"size":host["size"],"capabilities":spec["capabilities"],"optionalUpdate":true,"autoVerified":true});
    for key in ["notice", "streamlineFiles"] {
        if let Some(v) = spec.get(key) {
            engine[key] = v.clone()
        }
    }
    Some(json!({"engine":engine}))
}

fn claim(c: &Value) -> String {
    json!([
        c["component"],
        c["provider"],
        c["tag"],
        c["name"],
        c["url"],
        text(&c["version"]),
        c["size"],
        c["sha256"]
    ])
    .to_string()
}
fn file_name(c: &Value) -> String {
    format!("{}-{}.json", text(&c["component"]), hash(claim(c)))
}

#[derive(Default)]
pub struct Index {
    claims: HashMap<String, Value>,
    pub archives: HashMap<(String, String), Vec<Value>>,
    pub packs: Vec<Value>,
    pub releases: Vec<Value>,
    pub engines: Vec<Value>,
}
impl Index {
    pub fn read(profile: &Path) -> Self {
        let mut result = Self::default();
        let Ok(dir) = safe(profile, "component-library-v1/patch-contracts-v1") else {
            return result;
        };
        let Ok(entries) = fs::read_dir(&dir) else {
            return result;
        };
        let mut paths = entries.flatten().map(|e| e.path()).collect::<Vec<_>>();
        paths.sort();
        let mut records = Vec::new();
        let mut seen = HashMap::new();
        for path in paths {
            if path.extension().is_none_or(|s| s != "json")
                || !path
                    .symlink_metadata()
                    .is_ok_and(|m| m.len() <= 64 * 1024 && m.is_file())
            {
                continue;
            }
            let Ok(data) = read_json(&path, Value::Null) else {
                continue;
            };
            let c = &data["candidate"];
            let Some(filename) = path.file_name().and_then(|f| f.to_str()) else {
                continue;
            };
            let key = claim(c);
            if filename != file_name(c)
                && (filename != format!("{}-{}.json", text(&c["component"]), text(&c["sha256"]))
                    || seen.contains_key(&key))
            {
                continue;
            }
            let Some(record) = describe(c, &data["result"]) else {
                continue;
            };
            let pos = *seen.entry(key.clone()).or_insert(records.len());
            let item = (
                key,
                (
                    text(&c["component"]).to_owned(),
                    text(&c["sha256"]).to_owned(),
                ),
                record,
            );
            if pos == records.len() {
                records.push(item)
            } else {
                records[pos] = item
            }
        }
        for (key, archive, r) in records {
            for (k, list) in [
                ("pack", &mut result.packs),
                ("release", &mut result.releases),
                ("engine", &mut result.engines),
            ] {
                if let Some(v) = r.get(k) {
                    list.push(v.clone())
                }
            }
            result.archives.entry(archive).or_default().push(r.clone());
            result.claims.insert(key, r);
        }
        result
    }
    pub fn save(profile: &Path, c: &Value, result: &Value) -> Result<()> {
        ensure!(describe(c, result).is_some(), "组件兼容性核验记录无效");
        let mut candidate = json!({});
        for key in [
            "component",
            "provider",
            "name",
            "tag",
            "size",
            "sha256",
            "url",
            "version",
        ] {
            if let Some(v) = c.get(key) {
                candidate[key] = v.clone()
            }
        }
        let path = safe(
            profile,
            &format!(
                "component-library-v1/patch-contracts-v1/{}",
                file_name(&candidate)
            ),
        )?;
        write_json(&path, &json!({"candidate":candidate,"result":result}))
    }
    pub fn release(&self, c: &Value) -> Option<&Value> {
        if c["prerelease"] == true || c["withdrawn"] == true {
            return None;
        }
        self.claims.get(&claim(c))
    }
    pub fn archive(&self, component: &str, sha: &str) -> Option<&Value> {
        let list = self.archives.get(&(component.to_owned(), sha.to_owned()))?;
        list.iter()
            .rev()
            .find(|r| r["issue"].is_null())
            .or_else(|| list.first())
    }
    pub fn engine(&self, component: &str, sha: &str) -> Option<&Value> {
        self.engines
            .iter()
            .rev()
            .find(|e| e["component"] == component && e["sha256"] == sha)
    }
}
