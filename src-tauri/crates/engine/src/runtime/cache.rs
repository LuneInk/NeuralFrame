//! Pinned runtime store. Every path and network target comes from the
//! embedded catalog or a validated release contract. Never trust a filename
//! alone, including when reusing a file from another folder or an older view.
use super::*;
use crate::{
    archive,
    components::{self, Library, patches::Index, safe},
    download::{self, Transfer},
    hardware::models,
    library::inspection::stamp_with_time,
    storage,
};
use anyhow::Context;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    fs,
    sync::Mutex,
};
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn size(f: &Value) -> u64 {
    f["size"].as_u64().unwrap_or_default()
}
fn basename(v: &Value) -> &str {
    s(v).rsplit(['/', '\\']).next().unwrap_or_default()
}
pub fn transfer_size(pack: &Value) -> u64 {
    size(pack)
        + if pack["sha256"].is_string() {
            rows(&pack["files"])
                .iter()
                .filter(|f| pack["direct"][s(&f["path"])].is_string())
                .map(size)
                .sum()
        } else {
            0
        }
}
pub fn valid(file: &Path, f: &Value) -> bool {
    let sha = s(&f["sha256"]);
    if !file
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && !storage::is_redirect(&m) && m.len() == size(f))
    {
        return false;
    }
    verify_contents(file, sha, chrono::Utc::now().timestamp_millis(), || {
        stamp_with_time(file)
    })
}

fn verify_contents(
    file: &Path,
    sha: &str,
    started_ms: i64,
    stamp: impl Fn() -> Option<(String, i64)>,
) -> bool {
    static PROOFS: LazyLock<Mutex<HashMap<PathBuf, (String, String)>>> =
        LazyLock::new(Mutex::default);
    // A second write can share both timestamps while the filesystem clock
    // is still in the same tick. Only cache proofs older than two seconds.
    let before = stamp();
    let stable = before
        .as_ref()
        .is_some_and(|(_, time)| *time < started_ms - 2_000);
    if stable
        && let Some((id, _)) = &before
        && PROOFS
            .lock()
            .unwrap()
            .get(file)
            .is_some_and(|(prev, digest)| prev == id && digest == sha)
    {
        return true;
    }
    PROOFS.lock().unwrap().remove(file);
    if !storage::sha256(file).is_ok_and(|digest| digest == sha) {
        return false;
    }
    if before.is_some() && stamp() != before {
        return false;
    }
    if stable && let Some((id, _)) = before {
        let mut proofs = PROOFS.lock().unwrap();
        if proofs.len() >= 4096 {
            proofs.clear()
        }
        proofs.insert(file.to_owned(), (id, sha.to_owned()));
    }
    true
}
fn complete(root: &Path, p: &Value) -> Result<bool> {
    for file in rows(&p["files"]) {
        if !valid(&safe(root, s(&file["path"]))?, file) {
            return Ok(false);
        }
    }
    Ok(true)
}
fn available(root: &Path, p: &Value) -> bool {
    rows(&p["files"]).iter().all(|f| {
        safe(root, s(&f["path"])).is_ok_and(|file| {
            file.symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == size(f))
        })
    })
}
fn checked_copy(source: &Path, dest: &Path) -> Result<()> {
    let parent = dest.parent().context("无效的组件路径")?;
    storage::verify_parents(parent)?;
    fs::create_dir_all(parent)?;
    storage::replace::copy_exclusive(source, dest)?;
    Ok(())
}
fn validated(pack: &Value) -> Result<()> {
    const BAD: &str = "组件下载地址或校验值无效";
    let repo = pack["repository"]
        .as_str()
        .unwrap_or_else(|| s(&catalog()["repository"]));
    let files = rows(&pack["files"]);
    ensure!(
        !files.is_empty() && components::digest_id(s(&pack["contentId"])),
        "无效的组件标识"
    );
    let mut names = HashSet::new();
    let url = s(&pack["url"]);
    let mut count = 0;
    for f in files {
        let rel = s(&f["path"]);
        ensure!(
            names.insert(rel.to_lowercase())
                && components::digest_id(s(&f["sha256"]))
                && size(f) > 0,
            "无效的组件文件"
        );
        let Some(address) = pack["direct"][rel].as_str() else {
            continue;
        };
        count += 1;
        let name = basename(&f["path"]);
        if let Some(raw) = address.strip_prefix("https://raw.githubusercontent.com/") {
            let (vendor, remaining) = raw.split_once('/').context(BAD)?;
            let (project, rest) = remaining.split_once('/').context(BAD)?;
            let (rev, asset) = rest.split_once('/').context(BAD)?;
            ensure!(
                rev.len() == 40
                    && rev
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
                BAD
            );
            match (vendor, project, repo) {
                ("NVIDIA", "DLSS", "NVIDIA/DLSS") => {
                    ensure!(
                        matches!(
                            asset,
                            "LICENSE.txt"
                                | "lib/Windows_x86_64/rel/nvngx_dlss.dll"
                                | "lib/Windows_x86_64/rel/nvngx_dlssd.dll"
                                | "lib/Windows_x86_64/rel/nvngx_dlssg.dll"
                        ) && asset.rsplit('/').next()
                            == Some(name.strip_prefix("NVIDIA-").unwrap_or(name)),
                        BAD
                    )
                }
                ("NVIDIA-RTX", "Streamline", "RankFTW/rhi-repo") => ensure!(
                    name == "RTXFG-Streamline-LICENSE.txt" && asset == "license.txt",
                    BAD
                ),
                _ => bail!(BAD),
            }
        } else {
            let expected = if name == "LICENSE.txt" {
                "LICENSE"
            } else {
                name
            };
            ensure!(
                download::allowed_asset(address, repo, None, None)
                    && address
                        == format!(
                            "{}/{expected}",
                            url.replace("/releases/tag/", "/releases/download/")
                        ),
                BAD
            )
        }
    }
    if let Some(map) = pack["direct"].as_object() {
        ensure!(
            map.len() == count && count > 0 && pack["bundled"] != true,
            BAD
        )
    }
    if pack["bundled"] == true {
        return Ok(());
    }
    ensure!(
        size(pack) > 0 && transfer_size(pack) <= 512 * 1024 * 1024,
        BAD
    );
    if count == files.len() {
        let tag = url
            .strip_prefix(&format!("https://github.com/{repo}/releases/tag/"))
            .context(BAD)?;
        ensure!(
            tag.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && tag
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && !pack["sha256"].is_string()
                && !pack["archive"].is_string()
                && size(pack) == files.iter().map(size).sum::<u64>(),
            BAD
        );
    } else {
        ensure!(
            components::digest_id(s(&pack["sha256"]))
                && download::allowed_asset(url, repo, None, None),
            BAD
        )
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Local(HashMap<String, Vec<PathBuf>>);
impl Local {
    fn add(&mut self, sha: &Value, file: PathBuf) {
        if components::digest_id(s(sha)) && file.is_absolute() {
            let paths = self.0.entry(s(sha).to_owned()).or_default();
            if !paths.contains(&file) {
                paths.push(file)
            }
        }
    }
    pub(super) fn find(&self, f: &Value) -> Option<PathBuf> {
        self.0
            .get(s(&f["sha256"]))?
            .iter()
            .find(|p| valid(p, f))
            .cloned()
    }
}

pub struct Cache<'a> {
    lib: &'a Library,
    root: PathBuf,
    checks: Index,
}
struct Plan<'a> {
    copies: Vec<(PathBuf, &'a str)>,
    direct: Vec<Value>,
    archived: Vec<&'a Value>,
    archive: Option<PathBuf>,
    size: u64,
}

// Match the renderer error contract used by RuntimePayload.error(). Keep
// concrete Missing records intact so the UI can still offer the right packs.
fn runtime_error(message: impl Into<String>) -> anyhow::Error {
    crate::review::rejected("errRuntimeComponents", message)
}

impl<'a> Cache<'a> {
    pub fn new(lib: &'a Library) -> Self {
        Self {
            lib,
            root: lib.root.join("runtime"),
            checks: Index::read(&lib.profile),
        }
    }
    pub fn get(&self, id: &str) -> Result<&Value> {
        let p = components::pack(id)
            .or_else(|| self.checks.packs.iter().find(|p| p["id"] == id))
            .ok_or_else(|| runtime_error(format!("未知的配套组件：{id}")))?;
        validated(p).map_err(|e| runtime_error(e.to_string()))?;
        Ok(p)
    }
    pub fn required(&self, options: &Value) -> Result<Vec<String>> {
        let route = s(&options["route"]);
        let mut input = options.clone();
        if options["kind"] != "restore" && matches!(route, "sm86" | "sm86-delta") {
            let requested = options["config"]["graphics"].get("buildId");
            let id = match requested {
                Some(v) => s(v),
                None if route == "sm86" => "sm86-043-bugfix2-stock",
                _ => route,
            };
            ensure!(
                self.get(id).is_ok_and(|p| p["component"] == route),
                "所选 sm86 版本与当前路线不匹配。"
            );
            input["validatedBuild"] = json!(id);
        }
        super::required(&input)
    }
    pub fn store(&self, p: &Value) -> Result<PathBuf> {
        safe(&self.root, &format!("packs/{}", s(&p["contentId"])))
    }
    pub(super) fn candidates(&self) -> Local {
        let mut index = Local::default();
        for p in rows(&catalog()["packs"]).iter().chain(&self.checks.packs) {
            for f in rows(&p["files"]) {
                if let Ok(path) = self.store(p).and_then(|base| safe(&base, s(&f["path"]))) {
                    index.add(&f["sha256"], path)
                }
                if let Ok(path) = safe(&self.lib.payload, s(&f["path"])) {
                    index.add(&f["sha256"], path)
                }
            }
        }
        if let Ok(catalog) = self.lib.catalog() {
            for p in rows(&catalog["packages"]) {
                let Ok(base) = self.lib.directory(p) else {
                    continue;
                };
                for f in rows(&p["files"]) {
                    if let Ok(path) = safe(&base, s(&f["rel"])) {
                        index.add(&f["sha256"], path)
                    }
                }
            }
        }
        if let Ok(models) = models::index(&self.lib.profile) {
            for model in models {
                index.add(
                    &model["sha256"],
                    Path::new(s(&model["filePath"])).to_owned(),
                );
            }
        }
        if let Some(p) = components::pack("nr-3108")
            && let Some(f) = rows(&p["files"])
                .iter()
                .find(|f| s(&f["path"]).ends_with("nvngx_dlssnr.dll"))
        {
            index.add(
                &f["sha256"],
                self.lib
                    .profile
                    .join("neural-models/bundled-310.8.SF-v2.dll"),
            )
        }
        index
    }
    fn plan<'p>(&self, p: &'p Value, index: &Local) -> Result<Plan<'p>> {
        let mut plan = Plan {
            copies: vec![],
            direct: vec![],
            archived: vec![],
            archive: None,
            size: 0,
        };
        for f in rows(&p["files"]) {
            let rel = s(&f["path"]);
            let local = index.find(f).or_else(|| {
                safe(&self.lib.bundled, rel)
                    .ok()
                    .filter(|path| valid(path, f))
            });
            if let Some(path) = local {
                plan.copies.push((path, rel))
            } else if let Some(url) = p["direct"][rel].as_str() {
                let mut asset = f.clone();
                asset["url"] = url.into();
                plan.direct.push(asset);
                plan.size += size(f)
            } else {
                plan.archived.push(f)
            }
        }
        if !plan.archived.is_empty() && p["bundled"] != true {
            plan.archive = index.find(p);
            if plan.archive.is_none() {
                plan.size += size(p)
            }
        }
        Ok(plan)
    }
    pub fn require(&self, options: &Value) -> Result<()> {
        let ids = self.required(options)?;
        self.require_ids(&ids, &options["modelDownload"])
    }
    pub fn require_ids(&self, ids: &[String], model: &Value) -> Result<()> {
        let mut missing = Missing::new(Vec::new(), Vec::new());
        let mut local = None;
        let mut seen = HashSet::new();
        for id in ids.iter().filter(|id| seen.insert(*id)) {
            let p = self.get(id)?;
            if complete(&self.lib.payload, p)? {
                continue;
            }
            missing.dependencies.push(format!("runtime:{id}"));
            if p["bundled"] == true || complete(&self.store(p)?, p)? {
                continue;
            }
            let plan = self.plan(p, local.get_or_insert_with(|| self.candidates()))?;
            if plan.size > 0 {
                missing
                    .downloads
                    .push(json!({"name":p["name"],"size":plan.size}))
            }
        }
        if let Some(id) = model["downloadId"].as_str() {
            missing.dependencies.push(format!("model:{id}"));
            missing
                .downloads
                .push(json!({"name":model["name"],"size":model["downloadSize"]}));
        }
        if !missing.dependencies.is_empty() {
            return Err(missing.into());
        }
        Ok(())
    }
    pub fn list(&self, packages: &[Value]) -> Result<Vec<Value>> {
        let mut result = Vec::new();
        for p in rows(&catalog()["packs"])
            .iter()
            .chain(&self.checks.packs)
            .filter(|p| p["bundled"] != true)
        {
            let mut meta = p.clone();
            meta["trustedAdapter"] = json!(true);
            let downloaded = available(&self.lib.payload, p);
            let dir = self.store(p)?;
            let stored = !downloaded && available(&dir, p);
            let mut item = json!({"size":transfer_size(p),"repository":p.get("repository").unwrap_or(&catalog()["repository"]),
                "upstreams":rows(&p["upstreams"]),"downloaded":downloaded,"stored":stored,"cacheRoot":if stored{&dir}else{&self.lib.payload},
                "compatibility":components::compatibility(&meta,&self.checks)});
            for k in [
                "id",
                "name",
                "component",
                "version",
                "url",
                "sha256",
                "files",
            ] {
                if let Some(v) = p.get(k) {
                    item[k] = v.clone()
                }
            }
            if matches!(s(&p["component"]), "encore" | "mfg-universal") {
                item["engine"] =
                    components::describe_with_index(s(&p["component"]), p, &self.checks);
            }
            if let Some(r) = components::model_requirements(p) {
                item["modelRequirements"] = r
            }
            let ids = packages
                .iter()
                .filter(|local| {
                    let parts = rows(&local["files"]);
                    local["component"] == p["component"]
                        && !parts.is_empty()
                        && (parts.len() == 1
                            && s(&parts[0]["rel"]).to_lowercase().ends_with(".zip")
                            && parts[0]["sha256"] == p["sha256"]
                            && parts[0]["size"] == p["size"]
                            || parts.iter().all(|file| {
                                rows(&p["files"]).iter().any(|f| {
                                    basename(&f["path"]).eq_ignore_ascii_case(s(&file["rel"]))
                                        && file["sha256"] == f["sha256"]
                                })
                            }))
                })
                .map(|local| &local["id"])
                .collect::<Vec<_>>();
            item["packageIds"] = json!(ids);
            result.push(item)
        }
        Ok(result)
    }
}

struct Work<'a> {
    tx: &'a Transfer,
    source: &'a Value,
    event: &'a mut dyn FnMut(Value),
    context: Value,
}
impl Work<'_> {
    fn notify(&mut self, stage: &str, loaded: u64) {
        let mut step = self.context.clone();
        step["stage"] = json!(stage);
        step["loaded"] = json!(loaded);
        step["overallLoaded"] =
            json!(self.context["overallLoaded"].as_u64().unwrap_or_default() + loaded);
        (self.event)(step)
    }
    fn fetch(&mut self, root: &Path, asset: &Value, dest: &Path, offset: u64) -> Result<()> {
        let name = s(&self.context["name"]);
        self.tx
            .fetch(asset, root, dest, self.source, |mut step| {
                let n = step["loaded"].as_u64().unwrap_or_default() + offset;
                step.as_object_mut()
                    .unwrap()
                    .extend(self.context.as_object().unwrap().clone());
                step["loaded"] = json!(n);
                step["overallLoaded"] =
                    json!(self.context["overallLoaded"].as_u64().unwrap_or_default() + n);
                (self.event)(step)
            })
            .map_err(|e| runtime_error(format!("无法下载 {name}：{e}")))
    }
}
impl Cache<'_> {
    fn obtain(&self, p: &Value, index: &Local, temp: &Path, work: &mut Work<'_>) -> Result<()> {
        let plan = self.plan(p, index)?;
        work.tx.check()?;
        ensure!(
            p["bundled"] != true || plan.archived.is_empty(),
            "中文适配组件不完整，请重新下载管理器。"
        );
        let total = transfer_size(p);
        let mut offset = total.saturating_sub(plan.size);
        for (path, rel) in plan.copies {
            work.tx.check()?;
            checked_copy(&path, &safe(temp, rel)?)?;
        }
        for f in &plan.direct {
            work.fetch(&self.root, f, &safe(temp, s(&f["path"]))?, offset)?;
            offset += size(f);
        }
        if plan.archived.is_empty() {
            return Ok(());
        }
        let archive = safe(temp, "__archive.zip")?;
        if let Some(src) = plan.archive {
            checked_copy(&src, &archive)?;
            ensure!(valid(&archive, p), runtime_error("组件压缩包校验失败"))
        } else {
            work.fetch(&self.root, p, &archive, offset)?
        }
        work.tx.check()?;
        work.notify("verify", total);
        let extracted = safe(temp, "__unpacked")?;
        fs::create_dir(&extracted)?;
        archive::unpack(&archive, &extracted, &work.tx.stop)?;
        for f in plan.archived {
            work.tx.check()?;
            let source = safe(&extracted, s(f.get("archivePath").unwrap_or(&f["path"])))?;
            ensure!(
                valid(&source, f),
                runtime_error("组件压缩包内容与固定清单不一致")
            );
            checked_copy(&source, &safe(temp, s(&f["path"]))?)?;
        }
        Ok(())
    }
    fn publish(&self, p: &Value, index: &Local, work: &mut Work<'_>) -> Result<()> {
        let total = transfer_size(p);
        work.tx.check()?;
        work.notify("verify", 0);
        if complete(&self.lib.payload, p)? {
            return work.tx.check();
        }
        let store = self.store(p)?;
        if !complete(&store, p)? {
            work.tx.check()?;
            let staging = safe(&self.root, "staging")?;
            storage::verify_parents(&staging)?;
            fs::create_dir_all(&staging)?;
            let temp = tempfile::Builder::new()
                .prefix("runtime-")
                .tempdir_in(&staging)?;
            work.notify("prepare", 0);
            self.obtain(p, index, temp.path(), work)?;
            work.tx.check()?;
            ensure!(complete(temp.path(), p)?, runtime_error("组件缓存校验失败"));
            work.tx.check()?;
            for f in rows(&p["files"]) {
                let rel = s(&f["path"]);
                let dest = safe(&store, rel)?;
                let parent = dest.parent().context("无效的组件路径")?;
                storage::verify_parents(parent)?;
                fs::create_dir_all(parent)?;
                storage::replace::publish_file(&safe(temp.path(), rel)?, &dest)?;
            }
        }
        for f in rows(&p["files"]) {
            let rel = s(&f["path"]);
            let source = safe(&store, rel)?;
            let dest = safe(&self.lib.payload, rel)?;
            if valid(&dest, f) {
                continue;
            }
            work.tx.check()?;
            let parent = dest.parent().context("无效的组件路径")?;
            storage::verify_parents(parent)?;
            fs::create_dir_all(parent)?;
            let tmp = tempfile::Builder::new()
                .prefix("publish-")
                .tempdir_in(parent)?;
            let pending = tmp.path().join("view.pending");
            // Only immutable managed copies may share file data. User-owned
            // sources have already been copied to the verified pack store.
            if fs::hard_link(&source, &pending).is_err() {
                checked_copy(&source, &pending)?
            }
            ensure!(valid(&pending, f), runtime_error("组件缓存校验失败"));
            work.tx.check()?;
            storage::replace::publish_file(&pending, &dest)?;
        }
        work.tx.check()?;
        work.notify("ready", total);
        Ok(())
    }
    pub fn prepare(
        &self,
        ids: &[String],
        tx: &Transfer,
        source: &Value,
        mut progress: impl FnMut(Value),
    ) -> Result<()> {
        let mut unique = HashSet::new();
        let packs = ids
            .iter()
            .filter(|id| unique.insert(*id))
            .map(|id| self.get(id))
            .collect::<Result<Vec<_>>>()?;
        if packs.is_empty() {
            return tx.check();
        }
        let overall = packs.iter().map(|p| transfer_size(p)).sum::<u64>();
        let mut done = 0;
        let index = self.candidates();
        let staging = safe(&self.root, "staging")?;
        if let Ok(entries) = fs::read_dir(&staging) {
            for entry in entries.flatten() {
                let n = entry.file_name();
                let owned = n
                    .to_str()
                    .is_some_and(|s| s.starts_with("runtime-") || uuid::Uuid::try_parse(s).is_ok());
                if owned
                    && entry.file_type().is_ok_and(|t| t.is_dir())
                    && storage::verify_parents(&entry.path()).is_ok()
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        download::sweep(&self.root);
        for (i, p) in packs.iter().enumerate() {
            let n = transfer_size(p);
            let context = json!({"id":p["id"],"name":p["name"],"total":n,"index":i+1,"count":packs.len(),"overallLoaded":done,"overallTotal":overall});
            let mut work = Work {
                tx,
                source,
                event: &mut progress,
                context,
            };
            let result = self.publish(p, &index, &mut work);
            let _ = fs::remove_dir(&staging);
            result?;
            done += n;
        }
        tx.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_tick_overwrite_cannot_reuse_a_recent_runtime_digest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugin.dll");
        fs::write(&path, b"good").unwrap();
        let hash = storage::sha256(&path).unwrap();
        let same_stamp = || Some((String::from("same file and times"), 10_000));
        assert!(verify_contents(&path, &hash, 10_000, same_stamp));
        fs::write(&path, b"oops").unwrap();
        assert!(!verify_contents(&path, &hash, 10_000, same_stamp));
        assert!(!verify_contents(&path, &hash, 13_000, same_stamp));
        fs::write(&path, b"good").unwrap();
        assert!(verify_contents(&path, &hash, 13_000, same_stamp));
        let first = std::cell::Cell::new(true);
        assert!(verify_contents(&path, &hash, 14_000, || {
            assert!(first.replace(false), "stable proof should avoid rehashing");
            same_stamp()
        }));
    }

    #[test]
    fn all_pinned_transfers_are_valid_and_an_absent_view_requires_preparation() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::new(temp.path(), temp.path());
        let cache = Cache::new(&lib);
        for p in rows(&catalog()["packs"]) {
            let id = s(&p["id"]);
            cache.get(id).unwrap_or_else(|e| panic!("{id} {e}"));
        }
        let error = cache
            .require(&json!({"kind":"install","route":"feeder"}))
            .unwrap_err();
        let data = error.downcast_ref::<Missing>().unwrap().response();
        assert_eq!(data["code"], "errRuntimeComponents");
        assert!(!rows(&data["dependencies"]).is_empty());
        assert!(!lib.root.exists());
        assert!(cache.require(&json!({"kind":"restore"})).is_ok());
    }
    #[test]
    fn cancellation_and_unknown_ids_never_create_a_cache() {
        let temp = tempfile::tempdir().unwrap();
        let lib = Library::new(temp.path(), temp.path());
        let cache = Cache::new(&lib);
        let tx = Transfer::default();
        tx.cancel(false);
        assert!(
            cache
                .prepare(&["localization".into()], &tx, &Value::Null, |_| panic!())
                .is_err()
        );
        let error = cache
            .prepare(
                &["../invalid".into()],
                &Transfer::default(),
                &Value::Null,
                |_| panic!(),
            )
            .unwrap_err();
        assert_eq!(
            crate::review::response(&error),
            json!({"ok":false,"code":"errRuntimeComponents","message":"未知的配套组件：../invalid"})
        );
        assert!(!lib.root.exists())
    }
}
