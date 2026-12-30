//! Fetch a catalog selection by opaque ID. Validate provider identity again
//! before sending any request, including when rechecking a retained archive.
use super::*;
use crate::{
    archive,
    download::{self, Transfer},
    storage::optiscaler,
};
use std::sync::atomic::Ordering;

const INVALID: &str = "下载记录无效或缺少 SHA-256，请重新检查更新";
fn validate(c: &Value) -> Result<()> {
    let provider = text(&c["provider"]);
    let repo = text(&providers()[provider]["repo"]);
    let name = text(&c["name"]);
    ensure!(
        !repo.is_empty()
            && discovery::component_for(provider) == c["component"].as_str()
            && c["downloadable"] == true
            && discovery::matches(provider, name)
            && download::allowed_asset(text(&c["url"]), repo, Some(text(&c["tag"])), Some(name))
            && digest_id(text(&c["sha256"])),
        INVALID
    );
    Ok(())
}
fn zip_map(root: &Path, component: &str, record: &Value) -> Result<Value> {
    if record["runtime"].is_object() {
        let mut map = json!({});
        for f in rows(&record["runtime"]["files"]) {
            let file = safe(root, text(&f["archivePath"]))?;
            ensure!(runtime::valid(&file, f), "运行库压缩包校验失败");
            map[text(&f["rel"])] = json!(file);
        }
        return Ok(map);
    }
    let names = |k: &str| {
        rows(&definitions()[component][k])
            .iter()
            .map(|v| text(v).to_owned())
            .collect()
    };
    archive::map_files(root, component, names("files"), names("optionalFiles"))
}
fn runtime_matches(record: &Value, p: &Value) -> bool {
    let r = &record["runtime"];
    !r.is_object()
        || (r["component"] == p["component"]
            && compatibility::files_match(rows(&r["files"]), rows(&p["files"])))
}
fn release<'a>(c: &Value, record: &'a Value) -> Option<&'a Value> {
    if c["component"] != "optiscaler" {
        return None;
    }
    record.get("release").filter(|v| v.is_object()).or_else(|| {
        optiscaler::releases().iter().find(|r| {
            ["sha256", "size", "url"]
                .iter()
                .all(|key| r[*key] == c[*key])
        })
    })
}
fn event(c: &Value, name: &str, loaded: u64) -> Value {
    json!({"stage":name,"name":c["name"],"loaded":loaded,"total":c["size"]})
}

pub fn cancelled(transfer: &Transfer) -> Value {
    let discarded = transfer.discard.load(Ordering::Acquire);
    json!({"ok":false,"cancelled":true,"discarded":discarded,
        "message":if discarded{"下载已取消，临时分段已清理，未修改游戏文件"}else{"下载已暂停，已保留进度；再次下载将继续，未修改游戏文件"}})
}

pub fn download(
    lib: &Library,
    id: &str,
    tx: &Transfer,
    options: &Value,
    progress: impl FnMut(Value),
) -> Result<Value> {
    download_with(lib, id, tx, options, progress, |c, file, event| {
        tx.fetch(c, &lib.root, file, options, event)
    })
}
/// Offline parity tests can supply the archive bytes. Every source must meet
/// the identical catalog contract, size, digest and payload requirements.
pub fn download_with(
    lib: &Library,
    id: &str,
    tx: &Transfer,
    options: &Value,
    mut progress: impl FnMut(Value),
    receive: impl FnOnce(&Value, &Path, &mut dyn FnMut(Value)) -> Result<()>,
) -> Result<Value> {
    let result = || -> Result<Value> {
        tx.check()?;
        download::sweep(&lib.root);
        let index;
        let c = if let Some(model) = pinned_models().iter().find(|m| m["id"] == id) {
            model
        } else {
            index = read_index(lib)?;
            rows(&index["candidates"])
                .iter()
                .find(|c| c["id"] == id)
                .context(INVALID)?
        };
        validate(c)?;
        let provider = &providers()[text(&c["provider"])];
        let component = text(&c["component"]);
        let name = text(&c["name"]);
        progress(event(c, "prepare", 0));
        let pinned = pinned_model(c);
        let checks = Index::read(&lib.profile);
        let mut record = checks.release(c).cloned().unwrap_or_default();
        let state = compatibility(c, &checks);
        let assess = patches::offer(c).is_some()
            && (record.is_null() || record["issue"].is_string())
            && state["gameSelectable"] != true;
        let retain = !assess && retain_archive(c, &state);
        let catalog = lib.catalog()?;
        let mut cached_zip = None;
        if let Some(pkg) = cached(
            rows(&catalog["packages"]),
            c,
            record["issue"].is_string() || retain,
        ) {
            progress(event(c, "verify", 0));
            let valid = lib.verify(pkg).is_ok();
            tx.check()?;
            if valid {
                let root = lib.directory(pkg)?;
                cached_zip = archive_member(pkg, c)
                    .map(|f| safe(&root, text(&f["rel"])))
                    .transpose()?;
                let acceptable = if retain {
                    cached_zip.is_some()
                } else {
                    cached_zip.is_none() || provider["keepArchive"] == true
                };
                if !assess && acceptable && runtime_matches(&record, pkg) {
                    if component == "dlss-nr" && model_requirements(pkg).is_none() {
                        let mut spec = pkg.clone();
                        spec["files"] = json!({(MODEL):safe(&root,MODEL)?});
                        let model = lib.import_package(&spec, &tx.stop)?;
                        return Ok(downloaded(lib, &model, c));
                    }
                    if let Some(opti) = release(c, &record) {
                        runtime::prepare_opti(
                            lib,
                            opti,
                            cached_zip.as_deref(),
                            tx,
                            options,
                            &mut progress,
                        )?;
                        tx.check()?;
                    }
                    return Ok(downloaded(lib, pkg, c));
                }
            }
        }
        ensure!(patches::valid_size(&c["size"]), "组件文件大小超出范围");
        let staging = safe(&lib.root, "downloads")?;
        fs::create_dir_all(&staging)?;
        let temp = tempfile::tempdir_in(&staging)?;
        let file = if let Some(zip) = cached_zip {
            zip
        } else {
            let dest = safe(temp.path(), name)?;
            receive(c, &dest, &mut |mut p| {
                p["name"] = c["name"].clone();
                progress(p)
            })?;
            dest
        };
        progress(event(c, "verify", c["size"].as_u64().unwrap()));
        tx.check()?;
        ensure!(runtime::valid(&file, c), "组件压缩包校验失败");
        let mut files = None;
        let mut assessment = Value::Null;
        if name.to_ascii_lowercase().ends_with(".zip")
            && !retain
            && (provider["keepArchive"] != true || assess)
        {
            let root = safe(temp.path(), "unpacked")?;
            fs::create_dir(&root)?;
            archive::unpack(&file, &root, &tx.stop)?;
            ensure!(runtime::valid(&file, c), "组件压缩包校验失败");
            if assess {
                assessment = patches::assess(c, &root, &tx.stop)?;
                record = patches::describe(c, &assessment).unwrap_or_default();
            }
            if provider["keepArchive"] != true && !assessment["issue"].is_string() {
                files = Some(zip_map(&root, component, &record)?);
            }
        }
        if let Some(opti) = release(c, &record)
            && let Err(err) =
                runtime::prepare_opti(lib, opti, Some(&file), tx, options, &mut progress)
        {
            tx.check()?;
            if !assessment["members"].is_array() || err.downcast_ref::<std::io::Error>().is_some() {
                return Err(err);
            }
            assessment = json!({"issue":"preparation"});
        }
        let files = files.unwrap_or_else(|| json!({(name):file}));
        if let Some(model) = pinned {
            let actual = storage::sha256(Path::new(text(&files[MODEL])))?;
            ensure!(
                model["modelSha256"] == actual,
                "RankFTW 发布包内的模型 DLL 指纹不匹配"
            );
        }
        let mut spec = json!({"component":component,"files":files,"source":provider["repo"],"releaseUrl":c["releaseUrl"],
            "archiveSha256":c["sha256"],"patchArchive":assessment["issue"].is_string()||retain,"trustedAdapter":false});
        if pinned.is_none() {
            spec["version"] = json!(
                [&record["runtime"]["version"], &c["version"], &c["tag"]]
                    .into_iter()
                    .map(text)
                    .find(|s| !s.is_empty())
            );
        }
        tx.check()?;
        let pkg = lib.import_package(&spec, &tx.stop)?;
        if !assessment.is_null() {
            Index::save(&lib.profile, c, &assessment)?;
        }
        Ok(downloaded(lib, &pkg, c))
    };
    match result() {
        Err(_) if tx.cancelled() => Ok(cancelled(tx)),
        value => value,
    }
}
