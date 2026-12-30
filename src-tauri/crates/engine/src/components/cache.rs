//! Resolve cache ownership from trusted profiles, deployment receipts and
//! local package fingerprints. Missing evidence never authorizes deletion.
use super::*;
use crate::storage::{
    apply::{DGVOODOO, LUMENITE},
    optiscaler,
    transaction::{self, Transaction},
};
use anyhow::Context as _;
use chrono::{DateTime, SecondsFormat, Utc};
use std::{
    collections::{BTreeMap, HashMap},
    io,
    time::SystemTime,
};
use uuid::Uuid;

const IN_USE: &str = "游戏选择或历史记录正在引用";
const BUILT_IN: &str = "随软件维护的内置适配组件";
const UNVERIFIED: &str = "部分游戏安装或版本选择记录无法读取";
const MANUAL: &str = "手动导入组件需要原文件才能恢复";
const TEMPORARY: [&str; 4] = [
    "partial-downloads",
    "runtime/partial-downloads",
    "downloads",
    "staging",
];

#[derive(Default)]
pub struct Context {
    pub games: Vec<PathBuf>,
    pub tracked: Vec<PathBuf>,
    pub opti_versions: HashSet<String>,
}
fn first<'a>(values: &[&'a Value]) -> &'a str {
    values
        .iter()
        .map(|s| text(s))
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}
pub fn installed_references(manifest: &Value) -> Vec<Value> {
    let mut refs = vec![];
    for selection in std::iter::once(&manifest["componentSelection"]).chain(
        rows(&manifest["componentHistory"])
            .iter()
            .flat_map(|v| [&v["previousSelection"], &v["previousInstalledSelection"]]),
    ) {
        for (component, id) in entries(selection) {
            refs.push(json!({"component":component,"id":id}));
        }
    }
    let route = first(&[&manifest["route"], &manifest["mfg"]["backend"]]);
    if route == "encore" {
        let encore = &manifest["encore"];
        let target = text(&manifest["game"]["exe"]).replace('\\', "/");
        let proxy = encore["proxy"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("version.dll");
        let file = Path::new(&target)
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join(proxy)
            .to_string_lossy()
            .replace('\\', "/");
        let sha = entries(&encore["files"])
            .find(|(k, _)| k.replace('\\', "/").eq_ignore_ascii_case(&file))
            .map(|(_, v)| v);
        refs.push(json!({"component":"encore","id":first(&[&encore["packageId"],&manifest["encorePackageId"]]),"sha":sha}));
    }
    if route == "wuwa-proxy" {
        let loader = &manifest["mfgLoader"];
        refs.push(json!({"component":"mfg-universal","id":first(&[&loader["packageId"],&manifest["mfg"]["packageId"],&manifest["mfgPackageId"]]),
            "sha":first(&[&loader["sha256"],&manifest["mfg"]["sha256"]])}));
    }
    if let Some(sha) = manifest["neuralRendering"]["sha256"].as_str() {
        refs.push(json!({"component":"dlss-nr","sha":sha}));
    }
    for (key, c) in [
        ("mfgPackageId", "mfg-universal"),
        ("intelPackageId", "xemfg-intel"),
    ] {
        if let Some(id) = manifest["graphicsRoute"][key].as_str() {
            refs.push(json!({"component":c,"id":id}));
        }
    }
    refs
}
fn files_in(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.try_exists()? {
        return Ok(vec![]);
    }
    storage::verify_parents(dir)?;
    let mut files = fs::read_dir(dir)?
        .map(|e| e.map(|f| f.path()))
        .collect::<io::Result<Vec<_>>>()?;
    files.sort();
    Ok(files)
}
fn bytes(dir: &Path) -> Result<u64> {
    let mut count = 0u64;
    let mut pending = vec![dir.to_owned()];
    while let Some(folder) = pending.pop() {
        for file in files_in(&folder)? {
            let meta = file.symlink_metadata()?;
            if storage::is_redirect(&meta) {
                continue;
            }
            if meta.is_dir() {
                pending.push(file);
            } else if meta.is_file() {
                count = count.saturating_add(meta.len());
            }
        }
    }
    Ok(count)
}
fn releases(lib: &Library) -> Vec<Value> {
    let mut builds = optiscaler::releases().to_vec();
    builds.extend(patches::Index::read(&lib.profile).releases);
    builds
}
fn runtime_caches(lib: &Library, builds: &[Value]) -> Result<Vec<Value>> {
    let mut caches = vec![];
    let root = safe(&lib.profile, "components")?;
    if !root.is_dir() {
        return Ok(caches);
    }
    let mut known = vec![
        ("dgVoodoo2", text(&DGVOODOO["version"])),
        (
            "LumeniteFX",
            text(&LUMENITE["commit"]).get(..8).unwrap_or_default(),
        ),
    ];
    known.extend(builds.iter().map(|v| ("OptiScaler", text(&v["version"]))));
    for (name, version) in known {
        let base = format!("{name}-{version}");
        let mut files = vec![];
        let mut size = 0;
        let mut modified = SystemTime::UNIX_EPOCH;
        for filename in [base.clone(), format!("{base}.zip")] {
            let file = safe(&root, &filename)?;
            if !file.try_exists()? {
                continue;
            }
            let stat = fs::symlink_metadata(&file)?;
            if (filename == base && !stat.is_dir()) || (filename != base && !stat.is_file()) {
                continue;
            }
            modified = modified.max(stat.modified()?);
            if stat.is_dir() {
                size += bytes(&file)?;
                if let Ok(proof) = file.join(".preview-proof.json").symlink_metadata()
                    && proof.is_file()
                {
                    modified = modified.max(proof.modified()?);
                }
            } else {
                size += stat.len();
            }
            files.push(filename);
        }
        if !files.is_empty() {
            let date = DateTime::<Utc>::from(modified).to_rfc3339_opts(SecondsFormat::Millis, true);
            caches.push(json!({"id":format!("runtime-{base}"),"component":if name=="OptiScaler"{"optiscaler"}else{name},
                "version":version,"source":name,"at":date,"size":size,"selected":false,"bundled":false,"redownloadable":true,
                "removable":true,"protectedReason":"","runtimeFiles":files}));
        }
    }
    Ok(caches)
}
#[derive(Default)]
struct References {
    referenced: HashSet<String>,
    uncertain: bool,
    receipts: Vec<(PathBuf, Value)>,
    opti: HashSet<String>,
}
fn collect(known: &HashSet<&str>, value: &Value, out: &mut HashSet<String>) {
    match value {
        Value::String(s) if known.contains(s.as_str()) => {
            out.insert(s.clone());
        }
        Value::Array(arr) => {
            for item in arr {
                collect(known, item, out);
            }
        }
        Value::Object(o) => {
            for item in o.values() {
                collect(known, item, out);
            }
        }
        _ => (),
    }
}
fn references(
    lib: &Library,
    packages: &[Value],
    context: &Context,
    strict: bool,
) -> Result<References> {
    let mut refs = References {
        opti: context.opti_versions.clone(),
        ..Default::default()
    };
    let mut dirs = BTreeMap::new();
    let known = packages
        .iter()
        .map(|p| text(&p["id"]))
        .collect::<HashSet<_>>();
    for game in context.games.iter().filter(|d| d.is_absolute()) {
        dirs.insert(path_key(game), (game.clone(), false));
    }
    for game in context.tracked.iter().filter(|d| d.is_absolute()) {
        dirs.insert(path_key(game), (game.clone(), true));
    }
    for file in files_in(&safe(&lib.root, "games")?)? {
        let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !digest_id(&stem.to_ascii_lowercase())
            || file
                .extension()
                .is_none_or(|e| !e.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        let Ok(profile) = read_json(&file, Value::Null) else {
            refs.uncertain = true;
            continue;
        };
        if !profile.is_object() {
            refs.uncertain = true;
            continue;
        }
        collect(&known, &profile, &mut refs.referenced);
        let dir = Path::new(text(&profile["dir"]));
        if dir.is_absolute() {
            dirs.entry(path_key(dir)).or_insert((dir.into(), false));
        }
        if let Some(v) = profile["policies"]["optiscaler"]["buildVersion"].as_str() {
            refs.opti.insert(v.to_owned());
        }
    }
    if packages.is_empty() {
        return Ok(refs);
    }
    let mut identity = HashMap::new();
    let mut digest = HashMap::new();
    for p in packages {
        let c = text(&p["component"]);
        let id = text(&p["id"]);
        identity.insert((c, id), id);
        let file = match c {
            "encore" => "rtx-encore.dll",
            "mfg-universal" => "mfgunlocker.dll",
            "dlss-nr" => "nvngx_dlssnr.dll",
            _ => continue,
        };
        if let Some(f) = rows(&p["files"]).iter().find(|f| clean_name(f) == file) {
            digest.insert((c, text(&f["sha256"])), id);
        }
    }
    for (dir, tracked) in dirs.into_values() {
        let read = || -> Result<Option<Value>> {
            let file = safe(&dir, transaction::MANIFEST)?;
            if !file.try_exists()? {
                if strict && tracked && !dir.try_exists()? {
                    bail!("游戏所在目录不可用");
                }
                ensure!(
                    dir.ancestors().last().is_some_and(Path::exists),
                    "游戏所在磁盘不可用"
                );
                return Ok(None);
            }
            Ok(Transaction::begin_restore(&dir, true)?.active_manifest()?)
        };
        match read() {
            Ok(Some(manifest)) => {
                for r in installed_references(&manifest) {
                    let component = text(&r["component"]);
                    if let Some(id) = identity
                        .get(&(component, text(&r["id"])))
                        .or_else(|| digest.get(&(component, text(&r["sha"]))))
                    {
                        refs.referenced.insert((*id).to_owned());
                    }
                }
                refs.receipts.push((dir, manifest));
            }
            Ok(None) => (),
            Err(_) => refs.uncertain = true,
        }
    }
    Ok(refs)
}
fn binary(file: &Value) -> bool {
    let rel = clean_name(file);
    [".dll", ".exe", ".asi", ".addon32", ".addon64"]
        .iter()
        .any(|s| rel.ends_with(s))
}
fn identity_files(v: &Value) -> impl Iterator<Item = &Value> {
    let files = rows(&v["files"]);
    let has = files.iter().any(binary);
    files.iter().filter(move |f| !has || binary(f))
}
fn fingerprints(dir: &Path, manifest: &Value, sizes: &HashSet<u64>) -> Result<Vec<String>> {
    let mut result = vec![];
    let mut seen = HashSet::new();
    for rel in rows(&manifest["added"])
        .iter()
        .chain(rows(&manifest["replaced"]).iter().map(|r| &r["rel"]))
    {
        if !seen.insert(text(rel)) {
            continue;
        }
        let path = safe(dir, text(rel))?;
        if path.try_exists()? && path.is_file() && sizes.contains(&path.metadata()?.len()) {
            result.push(storage::sha256(&path)?);
        }
    }
    Ok(result)
}
fn drop_missing(row: &mut Value, key: &str, source: &Value) {
    if source.get(key).is_none() {
        updates::remove(row, key);
    }
}
fn version_inventory(lib: &Library, context: &Context) -> Result<Vec<Value>> {
    let catalog = lib.catalog()?;
    let packages = rows(&catalog["packages"]);
    let builds = releases(lib);
    let runtime = runtime::Cache::new(lib);
    let mut versions = vec![];
    let mut paired = HashSet::new();
    for pack in runtime.list(packages)? {
        let spec = runtime.get(text(&pack["id"]))?;
        let stored = runtime.store(spec)?.try_exists()?;
        let archives: Vec<_> = rows(&pack["packageIds"])
            .iter()
            .filter(|id| {
                packages.iter().any(|p| {
                    p["id"] == **id
                        && rows(&p["files"]).iter().any(|f| {
                            clean_name(f).ends_with(".zip") && f["sha256"] == spec["sha256"]
                        })
                })
            })
            .cloned()
            .collect();
        if pack["downloaded"] != true && !stored && archives.is_empty() {
            continue;
        }
        let ids = if stored || pack["downloaded"] == true {
            rows(&pack["packageIds"]).to_vec()
        } else {
            archives.clone()
        };
        for id in &ids {
            paired.insert(text(id).to_owned());
        }
        let files: Vec<_> = rows(&spec["files"])
            .iter()
            .map(|f| {
                let mut v = f.clone();
                v["rel"] = f["path"].clone();
                v
            })
            .collect();
        versions.push(json!({"id":format!("runtime:{}",text(&pack["id"])),"component":pack["component"],"name":pack["name"],"version":pack["version"],
            "packageIds":ids,"archives":archives,"pack":spec,"downloaded":pack["downloaded"],"stored":stored,"source":pack["repository"],"files":files}));
    }
    for p in packages {
        let id = text(&p["id"]);
        if paired.contains(id) {
            continue;
        }
        let component = text(&p["component"]);
        let opti = if component == "optiscaler" {
            builds.iter().find(|r| {
                p["archiveSha256"] == r["sha256"]
                    || rows(&p["files"]).iter().any(|f| f["sha256"] == r["sha256"])
            })
        } else {
            None
        };
        let reason = if definitions()[component]["internal"] == true || p["trustedAdapter"] == true
        {
            BUILT_IN
        } else if p["source"] == "从旧模型库迁入" {
            "由旧模型库维护"
        } else {
            ""
        };
        let mut row = json!({"id":id,"component":component,"name":definitions()[component]["name"],"version":p["version"],"source":p["source"],
            "optiVersion":opti.map(|r|&r["version"]),"packageIds":[id],"files":p["files"],"reason":reason});
        drop_missing(&mut row, "source", p);
        versions.push(row);
    }
    for legacy in runtime_caches(lib, &builds)? {
        if legacy["component"] == "optiscaler"
            && let Some(v) = versions
                .iter_mut()
                .find(|v| v["optiVersion"] == legacy["version"])
        {
            v["legacyFiles"] = legacy["runtimeFiles"].clone();
            v["legacyId"] = legacy["id"].clone();
            continue;
        }
        versions.push(json!({"id":legacy["id"],"component":legacy["component"],"name":legacy["source"],"version":legacy["version"],
            "packageIds":[],"files":[],"legacyFiles":legacy["runtimeFiles"]}));
    }
    let mut all = packages.to_vec();
    all.extend(
        versions
            .iter()
            .filter(|v| v["pack"].is_object() || v["legacyFiles"].is_array())
            .cloned(),
    );
    let refs = references(lib, &all, context, true)?;
    let sizes = versions
        .iter()
        .flat_map(identity_files)
        .filter_map(|f| f["size"].as_u64())
        .collect::<HashSet<_>>();
    let mut hashes = HashSet::new();
    let mut opti = refs.opti;
    let mut used = HashSet::new();
    let mut uncertain = refs.uncertain;
    for (dir, manifest) in &refs.receipts {
        for r in installed_references(manifest) {
            if let Some(hash) = r["sha"].as_str().filter(|s| !s.is_empty()) {
                hashes.insert(hash.to_owned());
            }
        }
        for revision in rows(&manifest["componentHistory"]) {
            for f in rows(&revision["files"]) {
                for field in ["after", "sha256"] {
                    if let Some(sha) = f[field].as_str() {
                        hashes.insert(sha.to_owned());
                    }
                }
            }
        }
        match fingerprints(dir, manifest, &sizes) {
            Ok(list) => hashes.extend(list),
            Err(_) => uncertain = true,
        }
        if let Some(version) = manifest["optiscaler"]["version"].as_str() {
            opti.insert(version.to_owned());
        }
        if let Some(id) = manifest["graphicsRoute"]["buildId"].as_str() {
            used.insert(id);
        }
        for rel in rows(&manifest["added"])
            .iter()
            .chain(rows(&manifest["replaced"]).iter().map(|r| &r["rel"]))
        {
            let file = text(rel)
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if matches!(
                file.as_str(),
                "dgvoodoo.conf" | "dgvoodoo.exe" | "dgvoodoocpl.exe"
            ) {
                used.insert("dgVoodoo2");
            }
            if file.starts_with("lumenite_") || file.starts_with("lumenite-") {
                used.insert("LumeniteFX");
            }
        }
    }
    for v in &mut versions {
        if uncertain {
            v["reason"] = json!(UNVERIFIED);
            continue;
        }
        let selected = std::iter::once(&v["id"])
            .chain(rows(&v["packageIds"]))
            .any(|id| refs.referenced.contains(text(id)))
            || identity_files(v).any(|f| hashes.contains(text(&f["sha256"])))
            || used.contains(text(&v["pack"]["id"]))
            || (v["component"] == "optiscaler"
                && opti.contains(first(&[&v["optiVersion"], &v["version"]])))
            || used.contains(text(&v["component"]));
        if selected {
            v["reason"] = json!(IN_USE);
        }
    }
    Ok(versions)
}

fn temporary(lib: &Library) -> Result<Vec<PathBuf>> {
    TEMPORARY.iter().map(|rel| safe(&lib.root, rel)).collect()
}
pub fn info(
    lib: &Library,
    context: &Context,
    packages: &[Value],
    reasons: &HashMap<String, String>,
) -> Result<Value> {
    let refs = references(lib, packages, context, false)?;
    let mut list = vec![];
    for p in packages {
        let size = rows(&p["files"])
            .iter()
            .filter_map(|f| f["size"].as_u64())
            .sum::<u64>();
        let selected = refs.referenced.contains(text(&p["id"]));
        let bundled = p["trustedAdapter"] == true;
        let redownloadable =
            !text(&p["archiveSha256"]).is_empty() || !rows(&p["releaseArchives"]).is_empty();
        let reason = if selected {
            IN_USE
        } else if bundled {
            BUILT_IN
        } else if refs.uncertain {
            UNVERIFIED
        } else if redownloadable {
            ""
        } else {
            MANUAL
        };
        let mut v = json!({"id":p["id"],"component":p["component"],"version":p["version"],"source":p["source"],
            "at":p["at"],"lastUsedAt":p["lastUsedAt"],"size":size,"selected":selected,"bundled":bundled,"redownloadable":redownloadable,
            "removable":reason.is_empty(),"protectedReason":reason});
        for key in ["source", "version"] {
            drop_missing(&mut v, key, p);
        }
        list.push(v);
    }
    list.extend(runtime_caches(lib, &releases(lib))?);
    for row in &mut list {
        if let Some(reason) = reasons.get(text(&row["id"])) {
            row["removable"] = json!(false);
            row["protectedReason"] = json!(reason);
        }
    }
    let partial = temporary(lib)?
        .iter()
        .map(|d| bytes(d))
        .sum::<Result<u64>>()?;
    let total = list.iter().filter_map(|v| v["size"].as_u64()).sum::<u64>() + partial;
    let removable = list
        .iter()
        .filter(|v| v["removable"] == true)
        .filter_map(|v| v["size"].as_u64())
        .sum::<u64>()
        + partial;
    Ok(
        json!({"packages":list,"totalBytes":total,"removableBytes":removable,"partialBytes":partial}),
    )
}

fn remove_files(
    lib: &Library,
    sources: &[PathBuf],
    ids: &HashSet<String>,
    include_temporary: bool,
) -> Result<&'static str> {
    let trash = safe(&lib.root, &format!("cleanup-{}", Uuid::new_v4()))?;
    fs::create_dir_all(&lib.root)?;
    fs::create_dir(&trash)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = vec![];
    let mut seen = HashSet::new();
    let mut publish = || -> Result<()> {
        for item in sources {
            let relative = item
                .strip_prefix(&lib.profile)?
                .to_str()
                .context("无效的组件路径")?;
            let source = safe(&lib.profile, relative)?;
            if !seen.insert(path_key(&source)) || !source.try_exists()? {
                continue;
            }
            let staged = safe(&trash, &moved.len().to_string())?;
            fs::rename(&source, &staged)?;
            moved.push((source, staged));
        }
        let mut catalog = lib.catalog()?;
        catalog["packages"]
            .as_array_mut()
            .context("无效的组件目录")?
            .retain(|p| !ids.contains(text(&p["id"])));
        write_json(&safe(&lib.root, "catalog.json")?, &catalog)
    };
    if let Err(error) = publish() {
        let mut recovery_error = None;
        for (source, staged) in moved.iter().rev() {
            if let Err(e) = fs::rename(staged, source) {
                recovery_error = Some(e);
            }
        }
        if let Some(e) = recovery_error {
            bail!("{error}。部分文件保留在 {}：{e}", trash.display());
        }
        let _ = fs::remove_dir(&trash);
        return Err(error);
    }
    let clear = || -> Result<()> {
        let mut dirs = vec![trash];
        if include_temporary {
            dirs.extend(temporary(lib)?);
        }
        for dir in dirs {
            if dir.try_exists()? {
                storage::verify_parents(&dir)?;
                fs::remove_dir_all(dir)?;
            }
        }
        Ok(())
    };
    Ok(if clear().is_err() {
        "组件记录已更新，部分临时文件稍后重试清理。"
    } else {
        ""
    })
}

pub fn operation(lib: &Library, context: &Context, options: &Value, clean: bool) -> Result<Value> {
    let mut protect = HashMap::new();
    for row in version_inventory(lib, context)? {
        if let Some(reason) = row["reason"].as_str().filter(|s| !s.is_empty()) {
            for id in [&row["id"], &row["legacyId"]]
                .into_iter()
                .chain(rows(&row["packageIds"]))
                .filter_map(Value::as_str)
            {
                protect.insert(id.to_owned(), reason.to_owned());
            }
        }
    }
    let snapshot = || info(lib, context, rows(&lib.catalog()?["packages"]), &protect);
    let before = snapshot()?;
    if !clean {
        return Ok(json!({"ok":true,"cache":before}));
    }
    let component = text(&options["component"]);
    let age = options["olderThanDays"]
        .as_f64()
        .or_else(|| text(&options["olderThanDays"]).parse().ok())
        .unwrap_or_default();
    let cutoff = if age > 0.0 && age.is_finite() {
        Some(Utc::now().timestamp_millis() as f64 - age * 86400000.0)
    } else {
        None
    };
    let temporary = component.is_empty() && cutoff.is_none();
    let mut count = 0;
    let mut size = if temporary {
        before["partialBytes"].as_u64().unwrap_or_default()
    } else {
        0
    };
    let mut sources = vec![];
    let mut ids = HashSet::new();
    for row in rows(&before["packages"]) {
        if row["removable"] != true || (!component.is_empty() && row["component"] != component) {
            continue;
        }
        if let Some(cutoff) = cutoff {
            let at = if text(&row["lastUsedAt"]).is_empty() {
                &row["at"]
            } else {
                &row["lastUsedAt"]
            };
            if updates::date(at).is_none_or(|at| at as f64 >= cutoff) {
                continue;
            }
        }
        count += 1;
        size += row["size"].as_u64().unwrap_or_default();
        let id = text(&row["id"]);
        ids.insert(id.to_owned());
        if let Some(files) = row["runtimeFiles"].as_array() {
            for f in files {
                sources.push(safe(&lib.profile, &format!("components/{}", text(f)))?);
            }
        } else {
            sources.push(lib.directory(&lib.package(id)?)?);
        }
    }
    let warning = remove_files(lib, &sources, &ids, temporary)?;
    Ok(
        json!({"ok":true,"removedPackages":count,"removedBytes":size,"warning":warning,"cache":snapshot()?}),
    )
}

fn invalid_selection(message: impl Into<String>) -> anyhow::Error {
    crate::review::rejected("errComponentLibrary", message)
}

pub fn manage(lib: &Library, context: &Context, ids: Option<&Value>) -> Result<Value> {
    let versions = version_inventory(lib, context)?;
    let Some(ids) = ids else {
        let result=versions.iter().map(|v|{
            let mut row=json!({"id":v["id"],"name":first(&[&v["name"],&v["component"]]),"version":v["version"],"reason":text(&v["reason"]),"source":v["source"]});
            drop_missing(&mut row,"source",v);row
        }).collect::<Vec<_>>();
        return Ok(json!({"ok":true,"versions":result}));
    };
    ensure!(
        !rows(ids).is_empty() && rows(ids).iter().all(Value::is_string),
        invalid_selection("请选择要删除的版本")
    );
    let chosen = rows(ids).iter().map(text).collect::<HashSet<_>>();
    let (selected, remaining): (Vec<_>, Vec<_>) = versions
        .iter()
        .partition(|v| chosen.contains(text(&v["id"])));
    ensure!(
        chosen.len() == selected.len(),
        invalid_selection("版本列表已变化，请重新选择")
    );
    if let Some(v) = selected.iter().find(|v| !text(&v["reason"]).is_empty()) {
        return Err(invalid_selection(format!(
            "{} · {} · {}",
            text(&v["name"]),
            text(&v["version"]),
            text(&v["reason"])
        )));
    }
    let retained = remaining
        .iter()
        .flat_map(|v| rows(&v["packageIds"]))
        .map(text)
        .collect::<HashSet<_>>();
    let ids = selected
        .iter()
        .flat_map(|v| rows(&v["packageIds"]))
        .map(text)
        .filter(|s| !retained.contains(s))
        .map(str::to_owned)
        .collect::<HashSet<_>>();
    let mut sources = ids
        .iter()
        .map(|id| lib.directory(&lib.package(id)?))
        .collect::<Result<Vec<_>>>()?;
    let mut shared = HashSet::new();
    for pack in rows(&runtime::catalog()["packs"])
        .iter()
        .filter(|p| p["bundled"] == true)
        .chain(
            remaining
                .iter()
                .filter(|v| v["downloaded"] == true || v["stored"] == true)
                .map(|v| &v["pack"]),
        )
    {
        for f in rows(&pack["files"]) {
            shared.insert(clean_name(f));
        }
    }
    let runtime = runtime::Cache::new(lib);
    for row in &selected {
        let pack = &row["pack"];
        if !pack.is_null() {
            let exclusive = rows(&pack["files"])
                .iter()
                .filter(|f| !shared.contains(&clean_name(f)))
                .collect::<Vec<_>>();
            ensure!(
                !(row["downloaded"] == true && exclusive.is_empty())
                    && !rows(&row["archives"])
                        .iter()
                        .any(|v| retained.contains(text(v))),
                invalid_selection("该版本与其他版本共用缓存，请一起选择")
            );
            if !remaining
                .iter()
                .any(|v| v["pack"]["contentId"] == pack["contentId"])
            {
                sources.push(runtime.store(pack)?);
            }
            for f in exclusive {
                sources.push(safe(&lib.payload, text(&f["path"]))?);
            }
        }
        for f in rows(&row["legacyFiles"]) {
            sources.push(safe(&lib.profile, &format!("components/{}", text(f)))?);
        }
    }
    let warning = remove_files(lib, &sources, &ids, false)?;
    Ok(json!({"ok":true,"removedVersions":selected.len(),"warning":warning}))
}
