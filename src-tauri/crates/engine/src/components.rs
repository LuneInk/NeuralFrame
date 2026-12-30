//! On-disk component library v1. A package is addressed by the contents of
//! its required files, independent of the release label and optional notices.
mod import;
mod order;
pub use order::*;
mod compatibility;
pub use compatibility::*;
mod policy;
mod seed;
use crate::{runtime, storage};
use anyhow::{Context, Result, anyhow, bail, ensure};
pub use import::now;
pub use policy::*;
pub use seed::pack;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};
use url::Url;

macro_rules! data {
    ($name:ident,$path:literal) => {
        pub fn $name() -> &'static Value {
            static DATA: LazyLock<Value> =
                LazyLock::new(|| serde_json::from_str(include_str!($path)).expect($path));
            &DATA
        }
    };
}
pub mod cache;
pub mod patches;
pub mod resolution;
pub mod updates;
data!(
    definitions,
    "../../../../src/core/component-definitions.json"
);
data!(providers, "../../../../src/core/component-sources.json");
data!(engines, "../../../../src/core/engine-builds.json");
data!(
    evidence,
    "../../../../src/shared/component-evidence-sources.json"
);

pub fn hash(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn digest_id(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
pub use crate::windows_path::key as path_key;
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn entries(v: &Value) -> impl Iterator<Item = (&String, &Value)> {
    v.as_object().into_iter().flatten()
}
fn clean_name(f: &Value) -> String {
    text(f.get("rel").unwrap_or(&f["path"]))
        .replace('\\', "/")
        .to_lowercase()
}
pub fn safe(root: &Path, rel: &str) -> Result<PathBuf> {
    ensure!(
        !rel.chars().any(|c| c < ' ' || "<>\"|?*".contains(c)),
        "无效的组件路径"
    );
    storage::checked_child(root, rel).context("无效的组件路径")
}
pub fn read_json(file: &Path, missing: Value) -> Result<Value> {
    let result = || -> Result<Value> {
        let meta = match file.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(missing),
            m => m?,
        };
        ensure!(
            meta.is_file() && !storage::is_redirect(&meta) && meta.len() <= 64 * 1024 * 1024,
            "invalid metadata"
        );
        Ok(serde_json::from_slice(&fs::read(file)?)?)
    };
    result().with_context(|| {
        format!(
            "组件记录损坏：{}",
            file.file_name().unwrap_or_default().to_string_lossy()
        )
    })
}
pub fn write_json(file: &Path, data: &Value) -> Result<()> {
    storage::atomic_write(file, &serde_json::to_vec_pretty(data)?, true)?;
    Ok(())
}

fn repos() -> &'static HashSet<String> {
    static REPOS: LazyLock<HashSet<String>> = LazyLock::new(|| {
        let mut repos = HashSet::new();
        repos.insert(text(&runtime::catalog()["repository"]).to_lowercase());
        for (_, p) in entries(providers()) {
            repos.insert(text(&p["repo"]).to_lowercase());
        }
        for p in rows(&runtime::catalog()["packs"]) {
            if let Some(r) = p["repository"].as_str() {
                repos.insert(r.to_lowercase());
            }
            for s in rows(&p["upstreams"]) {
                if let Ok(u) = Url::parse(text(&s["url"]))
                    && u.scheme() == "https"
                    && u.host_str() == Some("github.com")
                {
                    repos.insert(
                        u.path()
                            .split('/')
                            .filter(|s| !s.is_empty())
                            .take(2)
                            .collect::<Vec<_>>()
                            .join("/")
                            .to_lowercase(),
                    );
                }
            }
        }
        repos
    });
    &REPOS
}

pub fn project_url(key: &Value) -> Option<String> {
    let homepage = format!(
        "https://github.com/{}",
        text(&runtime::catalog()["repository"])
    );
    if let Some(k) = key.as_str() {
        return Some(match k {
            "github" => homepage,
            "releases" => format!("{homepage}/releases/latest"),
            "amd-afmf" => "https://www.amd.com/en/products/software/adrenalin/afmf.html".into(),
            "f7Source" => format!("{homepage}/blob/main/overlay/performance-panel.hpp"),
            _ => return None,
        });
    }
    let url = Url::parse(key["componentSource"].as_str()?).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let parts = url
        .path()
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if entries(evidence()).any(|(_, e)| e["url"] == url.as_str())
        || (parts.len() == 2 || parts.get(2) == Some(&"releases"))
            && repos().contains(&parts[..2].join("/").to_lowercase())
    {
        Some(url.into())
    } else {
        None
    }
}

pub(crate) fn info(component: &str, known: Option<&Value>) -> Value {
    if let Some(version) = known {
        let mut v = version.clone();
        v["component"] = json!(component);
        v["verified"] = json!(true);
        v["compatible"] = json!(true);
        v["label"] = json!(if version["recommended"] == true {
            "推荐版本 · 游戏页可选"
        } else {
            "已验证 · 游戏页可选"
        });
        v["reason"] = json!(if version["autoVerified"] == true {
            "已核验此补丁的文件、配置和配套依赖，可在对应游戏路线中选择。"
        } else {
            "文件指纹与已适配原版一致；由游戏安装路线应用。"
        });
        v
    } else {
        json!({"component":component,"verified":false,"compatible":false,"recommended":false,"capabilities":{},"label":"未验证","reason":"此文件指纹尚未验证配置协议和加载链；可下载保留，暂不能应用。"})
    }
}
pub fn engine_info(component: &str, sha256: &str) -> Value {
    info(
        component,
        rows(&engines()[component]["versions"])
            .iter()
            .find(|v| v["sha256"] == sha256),
    )
}
pub fn recommended(component: &str) -> Value {
    info(
        component,
        rows(&engines()[component]["versions"])
            .iter()
            .find(|v| v["recommended"] == true),
    )
}
pub fn describe_engine(component: &str, pkg: &Value) -> Value {
    describe_with_index(component, pkg, &patches::Index::default())
}
pub fn describe_with_index(component: &str, pkg: &Value, checks: &patches::Index) -> Value {
    let engine = &engines()[component];
    let unknown = || info(component, None);
    if engine.is_null() || pkg["component"].is_string() && pkg["component"] != component {
        return unknown();
    }
    let versions = rows(&engine["versions"]);
    let Some(files) = pkg["files"].as_array() else {
        let digest = pkg
            .get("archiveSha256")
            .filter(|v| v.is_string())
            .unwrap_or(&pkg["sha256"]);
        let checked = if pkg["provider"].is_string() {
            checks.release(pkg)
        } else {
            checks.archive(component, text(digest))
        }
        .and_then(|e| e.get("engine"));
        let found = versions
            .iter()
            .find(|v| v["sha256"] == pkg["sha256"] || v["archiveSha256"] == *digest);
        if let Some(v) = found
            && pkg["provider"].is_string()
        {
            static VERSION: LazyLock<regex::Regex> =
                LazyLock::new(|| regex::Regex::new(r"[0-9]+\.[0-9]+\.[0-9]+").unwrap());
            let tag = text(&pkg["tag"]);
            if tag.strip_prefix(['v', 'V']).unwrap_or(tag) != text(&v["version"])
                || VERSION
                    .find(text(&pkg["name"]))
                    .is_some_and(|m| v["version"] != m.as_str())
            {
                let mut result = info(component, checked);
                result["releaseMismatch"] = json!(checked.is_none());
                return result;
            }
        }
        return info(component, found.or(checked));
    };
    let named = |f: &Value, name: &Value| {
        clean_name(f)
            .rsplit('/')
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case(text(name)))
    };
    let matched = files
        .iter()
        .filter(|f| named(f, &engine["name"]))
        .collect::<Vec<_>>();
    let [file] = matched.as_slice() else {
        return unknown();
    };
    if file["bitness"].is_number() && file["bitness"] != 64 {
        return unknown();
    }
    let same = |f: &Value, v: &Value| {
        f["sha256"] == v["sha256"] && (f["size"].is_null() || f["size"] == v["size"])
    };
    let Some(version) = versions.iter().find(|v| same(file, v)).or_else(|| {
        checks
            .engine(component, text(&file["sha256"]))
            .filter(|v| same(file, v))
    }) else {
        return unknown();
    };
    let notice = version.get("notice").unwrap_or(&engine["notice"]);
    let mut out = info(component, Some(version));
    let bad = |key: &str, label: &str, reason: &str| {
        let mut out = unknown();
        out["version"] = version["version"].clone();
        out[key] = json!(true);
        out["label"] = json!(label);
        out["reason"] = json!(reason);
        out
    };
    if files
        .iter()
        .any(|f| named(f, &notice["name"]) && !same(f, notice))
    {
        return bad(
            "noticeMismatch",
            "配套声明与引擎版本不符",
            "请重新导入与引擎版本匹配的原版第三方声明。",
        );
    }
    if component == "mfg-universal" {
        let expected = rows(&version["streamlineFiles"]);
        let matches = |f: &Value, spec: &Value| {
            clean_name(f).eq_ignore_ascii_case(text(&spec["name"])) && same(f, spec)
        };
        if files.iter().any(|f| {
            clean_name(f).starts_with("rtxmfg-streamline/")
                && !expected.iter().any(|s| matches(f, s))
        }) {
            return bad(
                "streamlineMismatch",
                "配套 Streamline 文件与引擎版本不符",
                "请重新导入原版 MFGUnlocker 发布包中的 RTXMFG-Streamline 文件；旧版引擎不支持携带该目录。",
            );
        }
        out["capabilities"]["sceneFeedStreamline"] = json!(
            !expected.is_empty() && expected.iter().all(|s| files.iter().any(|f| matches(f, s)))
        );
    }
    out
}

#[derive(Clone, Debug)]
pub struct Library {
    pub profile: PathBuf,
    pub root: PathBuf,
    pub payload: PathBuf,
    pub bundled: PathBuf,
    pub overlay: PathBuf,
}
impl Library {
    pub fn new(profile: &Path, resources: &Path) -> Self {
        Self {
            profile: profile.to_owned(),
            root: profile.join("component-library-v1"),
            payload: runtime::view_path(profile),
            bundled: resources.join("payload"),
            overlay: resources.join("overlay"),
        }
    }
    pub fn catalog(&self) -> Result<Value> {
        let file = safe(&self.root, "catalog.json")?;
        let result = read_json(&file, json!({"schema":1,"packages":[]}))?;
        ensure!(
            result["schema"] == 1 && result["packages"].is_array(),
            "不支持的组件目录格式"
        );
        Ok(result)
    }
    pub fn package(&self, id: &str) -> Result<Value> {
        ensure!(digest_id(id), "无效的组件版本");
        rows(&self.catalog()?["packages"])
            .iter()
            .find(|p| p["id"] == id && definitions().get(text(&p["component"])).is_some())
            .cloned()
            .context("组件版本不存在")
    }
    pub fn directory(&self, p: &Value) -> Result<PathBuf> {
        let id = text(&p["id"]);
        ensure!(digest_id(id), "无效的组件版本");
        safe(&self.root, &format!("packages/{id}"))
    }
    pub fn verify(&self, p: &Value) -> Result<()> {
        let root = self.directory(p)?;
        ensure!(!rows(&p["files"]).is_empty(), "无效的组件清单");
        for f in rows(&p["files"]) {
            let rel = text(&f["rel"]);
            let path = safe(&root, rel)?;
            ensure!(
                path.is_file() && storage::sha256(&path)? == f["sha256"],
                "组件文件已变化或缺失，请重新下载：{rel}"
            );
        }
        Ok(())
    }
    pub fn present(&self, p: &Value) -> bool {
        let Ok(root) = self.directory(p) else {
            return false;
        };
        !rows(&p["files"]).is_empty()
            && rows(&p["files"]).iter().all(|f| {
                safe(&root, text(&f["rel"])).is_ok_and(|file| {
                    file.symlink_metadata()
                        .is_ok_and(|m| m.is_file() && (f["size"].is_null() || f["size"] == m.len()))
                })
            })
    }
}
