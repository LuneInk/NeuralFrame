use super::*;
use crate::{
    hardware::{enhanced::inspect_dlssg_binary, models},
    library::version::Version,
    pe::Pe,
};
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) static PUBLISH: Mutex<()> = Mutex::new(());
const INVALID: &str = "无效的组件清单";
fn cancelled(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Acquire), "已取消下载。");
    Ok(())
}
fn is_optional(def: &Value, name: &Value) -> bool {
    rows(&def["optionalFiles"]).contains(name)
}
fn valid_files(spec: &Value) -> Result<Vec<(&String, &Value)>> {
    let component = text(&spec["component"]);
    let def = definitions().get(component).context("未知组件")?;
    let mut files = entries(&spec["files"]).collect::<Vec<_>>();
    ensure!((1..=200).contains(&files.len()), INVALID);
    let archive = spec["patchArchive"] == true
        && files.len() == 1
        && files[0].0.to_ascii_lowercase().ends_with(".zip")
        && digest_id(text(&spec["archiveSha256"]));
    let legacy = component == "mfg-universal"
        && files
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("rtxmfg.dll"))
        && !files
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case("mfgunlocker.dll"));
    let old = json!(["RTXMFG.dll"]);
    let expected = if legacy {
        rows(&old)
    } else {
        rows(&def["files"])
    };
    if !archive && !expected.is_empty() {
        ensure!(
            expected
                .iter()
                .all(|n| !text(&spec["files"][text(n)]).is_empty()),
            "组件包不完整，缺少配套文件"
        );
        ensure!(
            files.iter().all(|(n, _)| expected
                .iter()
                .chain(rows(&def["optionalFiles"]))
                .any(|s| s == n.as_str())),
            "组件包含未声明文件"
        );
    }
    // ICU orders underscore, hyphen and period ahead of letters in pinned
    // filenames. That order forms part of the existing package ID.
    files.sort_by_cached_key(|(n, _)| {
        n.to_lowercase()
            .chars()
            .map(|c| match c {
                '_' => '\x01',
                '-' => '\x02',
                '.' => '\x03',
                _ => c,
            })
            .collect::<String>()
    });
    let mut paths = HashSet::new();
    for (rel, file) in &files {
        ensure!(
            paths.insert(rel.replace('\\', "/").to_lowercase())
                && !rel.eq_ignore_ascii_case("package.json")
                && file.is_string(),
            INVALID
        );
    }
    Ok(files)
}
fn entry(component: &str, rel: &str, path: &Path) -> Result<Value> {
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_file()
            && !storage::is_redirect(&metadata)
            && metadata.len() <= 512 * 1024 * 1024,
        "无效或过大的组件文件"
    );
    let name = rel.to_lowercase();
    let binary = matches!(
        name.rsplit('.').next(),
        Some("dll" | "asi" | "addon32" | "addon64" | "exe")
    );
    let mut pe = Pe::open(path).ok().flatten();
    let bits = pe
        .as_ref()
        .and_then(|pe| pe.bitness(binary && !name.ends_with(".exe"), false));
    let mut info = Value::Null;
    let mut version = None;
    if binary {
        ensure!(bits.is_some(), "不是有效的 Windows 二进制：{rel}");
        if name.contains("32") || name.contains("winmm") {
            ensure!(bits == Some(32), "需要 32 位组件：{rel}")
        } else {
            ensure!(bits == Some(64), "需要 64 位组件：{rel}")
        }
        let v = pe.as_mut().map(Version::read).unwrap_or_default();
        version = v.number();
        match component {
            "dlss-nr" => {
                info = models::inspect(path, true);
                ensure!(info["valid"] == true, "不是有效的神经渲染模型");
            }
            "dlss-fg" => {
                info = inspect_dlssg_binary(path);
                ensure!(info["valid"] == true, "不是有效的 NVIDIA 帧生成运行库");
            }
            "dlss-sr" | "dlss-rr" => {
                let (kind, product, error) = if component == "dlss-sr" {
                    ("sr", "DLSS Super Resolution", "不是有效的 DLSS 超分运行库")
                } else {
                    (
                        "rr",
                        "DLSS Ray Reconstruction",
                        "不是有效的 DLSS 光线重建运行库",
                    )
                };
                ensure!(v.matches_nvidia(kind), error);
                if !v.mentions(product) {
                    info = models::inspect(path, true);
                    ensure!(info["kind"] == format!("dlss_{kind}"), error)
                }
            }
            _ => (),
        }
    }
    let digest = if let Some(s) = info["sha256"].as_str() {
        s.to_owned()
    } else {
        storage::sha256(path)?
    };
    let mut row =
        json!({"rel":rel,"sha256":digest,"size":metadata.len(),"version":version,"bitness":bits});
    if component == "dlss-nr" && info["architectures"].is_array() {
        row["architectures"] = info["architectures"].clone()
    }
    Ok(row)
}

fn assess(profile: &Path, component: &str, files: &[Value]) -> Result<()> {
    if matches!(component, "encore" | "mfg-universal") {
        let engine = describe_with_index(
            component,
            &json!({"files":files}),
            &patches::Index::read(profile),
        );
        if engine["noticeMismatch"] == true || engine["streamlineMismatch"] == true {
            bail!("{}", text(&engine["reason"]))
        }
    }
    Ok(())
}
fn label(input: &Value, default: &str, limit: usize) -> String {
    let s = match input {
        Value::Number(n) => n.to_string(),
        Value::String(s) if !s.is_empty() => s.clone(),
        _ => default.to_owned(),
    };
    let mut len = 0;
    s.chars()
        .take_while(|c| {
            len += c.len_utf16();
            len <= limit
        })
        .collect()
}
pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Library {
    pub fn import_package(&self, spec: &Value, stop: &AtomicBool) -> Result<Value> {
        cancelled(stop)?;
        let component = text(&spec["component"]);
        let def = &definitions()[component];
        let mut files = Vec::new();
        for (rel, file) in valid_files(spec)? {
            cancelled(stop)?;
            safe(&self.root, rel)?;
            files.push(entry(component, rel, Path::new(text(file)))?);
        }
        if files.len() == 1
            && text(&files[0]["rel"]).to_lowercase().ends_with(".zip")
            && spec["archiveSha256"].is_string()
        {
            ensure!(
                files[0]["sha256"] == spec["archiveSha256"],
                "组件压缩包校验失败"
            )
        }
        assess(&self.profile, component, &files)?;
        let identity = files
            .iter()
            .filter(|f| !is_optional(def, &f["rel"]))
            .map(|f| [&f["rel"], &f["sha256"]])
            .collect::<Vec<_>>();
        let id = hash(serde_json::to_vec(&(component, identity))?);
        let _guard = PUBLISH.lock().map_err(|_| anyhow!("组件目录正忙"))?;
        cancelled(stop)?;
        let mut catalog = self.catalog()?;
        let packages = catalog["packages"].as_array_mut().unwrap();
        let index = packages.iter().position(|p| p["id"] == id);
        let dest = safe(&self.root, &format!("packages/{id}"))?;
        let mut retained = Vec::new();
        let mut pkg = if let Some(i) = index {
            let old = &packages[i];
            ensure!(
                old["component"] == component && old["files"].is_array(),
                "组件记录损坏：catalog.json"
            );
            let mut p = old.clone();
            if p["trustedAdapter"] != true && spec["trustedAdapter"] == true {
                p["trustedAdapter"] = json!(true);
                p["version"] = json!(label(&spec["version"], text(&old["version"]), 100));
                p["source"] = json!(label(&spec["source"], "已适配组件缓存", 200));
            }
            if files[0]["architectures"].is_array() && !old["files"][0]["architectures"].is_array()
            {
                p["files"] = json!(files)
            }
            let sha = &spec["archiveSha256"];
            if sha.is_string()
                && sha != &old["archiveSha256"]
                && !rows(&old["releaseArchives"])
                    .iter()
                    .any(|e| e["sha256"] == *sha)
            {
                let mut history = rows(&old["releaseArchives"]).to_vec();
                history.push(json!({"sha256":sha,"releaseUrl":spec["releaseUrl"]}));
                p["releaseArchives"] = json!(history);
            }
            let old_files = rows(&old["files"]);
            let missing = files.iter().any(|file| {
                !old_files
                    .iter()
                    .any(|old| old["rel"] == file["rel"] && old["sha256"] == file["sha256"])
            });
            let valid = !missing
                && assess(&self.profile, component, old_files).is_ok()
                && self.verify(old).is_ok();
            cancelled(stop)?;
            if valid {
                if &p != old {
                    write_json(&safe(&dest, "package.json")?, &p)?;
                    packages[i] = p.clone();
                    write_json(&safe(&self.root, "catalog.json")?, &catalog)?;
                }
                return Ok(p);
            }
            for f in old_files {
                if !is_optional(def, &f["rel"]) || files.iter().any(|new| new["rel"] == f["rel"]) {
                    continue;
                }
                let mut candidate = files.clone();
                candidate.push(f.clone());
                if assess(&self.profile, component, &candidate).is_err() {
                    continue;
                }
                let old_file = safe(&dest, text(&f["rel"]))?;
                if old_file.is_file() && storage::sha256(&old_file)? == f["sha256"] {
                    retained.push(f.clone())
                }
            }
            p
        } else {
            let default = files[0]["version"].as_str().unwrap_or("手动导入");
            json!({"id":id,"component":component,"version":label(&spec["version"],default,100),
                "source":label(&spec["source"],"手动导入",200),"releaseUrl":spec["releaseUrl"],"archiveSha256":spec["archiveSha256"],
                "at":now(),"trustedAdapter":spec["trustedAdapter"]==true})
        };
        pkg["files"] = json!(files.iter().chain(retained.iter()).collect::<Vec<_>>());
        let staging = safe(&self.root, "staging")?;
        storage::verify_parents(&staging)?;
        fs::create_dir_all(&staging)?;
        let tmp = tempfile::tempdir_in(&staging)?;
        for f in &files {
            cancelled(stop)?;
            let rel = text(&f["rel"]);
            let file = safe(tmp.path(), rel)?;
            let source = Path::new(text(&spec["files"][rel]));
            fs::create_dir_all(file.parent().unwrap())?;
            storage::replace::copy_exclusive(source, &file)?;
            ensure!(
                storage::sha256(&file)? == f["sha256"],
                "复制期间组件发生变化"
            );
        }
        write_json(&tmp.path().join("package.json"), &pkg)?;
        fs::create_dir_all(dest.parent().unwrap())?;
        storage::verify_parents(&dest)?;
        // After the first publication a late cancel cannot split the package.
        cancelled(stop)?;
        if dest.exists() {
            for rel in files
                .iter()
                .map(|f| text(&f["rel"]))
                .chain(["package.json"])
            {
                let target = safe(&dest, rel)?;
                let parent = target.parent().unwrap();
                storage::verify_parents(parent)?;
                fs::create_dir_all(parent)?;
                storage::replace::publish_file(&safe(tmp.path(), rel)?, &target)?;
            }
        } else {
            fs::rename(tmp.path(), &dest)?;
        }
        if let Some(i) = index {
            packages[i] = pkg.clone()
        } else {
            packages.push(pkg.clone())
        }
        write_json(&safe(&self.root, "catalog.json")?, &catalog)?;
        Ok(pkg)
    }
    pub fn mark_used(&self, selection: &Value) -> Result<()> {
        let ids = entries(selection)
            .filter_map(|(_, id)| id.as_str())
            .collect::<HashSet<_>>();
        if ids.is_empty() {
            return Ok(());
        }
        let _guard = PUBLISH.lock().map_err(|_| anyhow!("组件目录正忙"))?;
        let mut catalog = self.catalog()?;
        let time = now();
        for p in catalog["packages"].as_array_mut().unwrap() {
            if ids.contains(text(&p["id"])) {
                p["lastUsedAt"] = time.clone().into()
            }
        }
        write_json(&safe(&self.root, "catalog.json")?, &catalog)
    }
}
