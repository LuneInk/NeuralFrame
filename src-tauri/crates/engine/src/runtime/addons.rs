//! Prepare verified optional dependencies outside the game, in a private
//! extraction directory. The old cache stays usable until validation succeeds.
use super::{Cache, valid};
use crate::{
    archive,
    components::{Library, safe},
    download::Transfer,
    storage::{
        self,
        apply::{DGVOODOO, LUMENITE},
        optiscaler, proof, replace,
    },
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

fn s(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
const INVALID: &str = "组件缓存校验失败";
const UNKNOWN: &str = "未知的缓存组件";
const NOTICE: &[u8] = include_bytes!("../../../../../assets/licenses/Streamline-FG-NOTICES.txt");
const PRIVATE: [&str; 6] = [
    "nvngx_dlssg.dll",
    "sl.interposer.dll",
    "sl.common.dll",
    "sl.dlss_g.dll",
    "sl.reflex.dll",
    "sl.pcl.dll",
];
struct Preparation<'a> {
    lib: &'a Library,
    tx: &'a Transfer,
    options: &'a Value,
    progress: &'a mut dyn FnMut(Value),
}

fn checked_copy(src: &Path, dest: &Path, entry: &Value) -> Result<()> {
    ensure!(valid(src, entry), INVALID);
    let parent = dest.parent().context(INVALID)?;
    storage::verify_parents(parent)?;
    fs::create_dir_all(parent)?;
    replace::copy_file(src, dest, true, false)?;
    ensure!(valid(dest, entry), INVALID);
    Ok(())
}

fn swap(tmp: tempfile::TempDir, base: &Path) -> Result<()> {
    let parent = base.parent().context(INVALID)?;
    storage::verify_parents(parent)?;
    if base.try_exists()? {
        let meta = base.symlink_metadata()?;
        ensure!(meta.is_dir() && !storage::is_redirect(&meta), INVALID);
        let old = tempfile::Builder::new()
            .prefix("previous-")
            .tempdir_in(parent)?;
        let backup = old.path().join("saved");
        fs::rename(base, &backup)?;
        if let Err(e) = fs::rename(tmp.path(), base) {
            if let Err(restore) = fs::rename(&backup, base) {
                let retained = old.keep();
                bail!("{e}；无法恢复原缓存：{restore} ({})", retained.display())
            }
            return Err(e.into());
        }
    } else {
        fs::rename(tmp.path(), base)?;
    }
    Ok(())
}

impl Preparation<'_> {
    fn download(&mut self, pin: &Value, dest: &Path) -> Result<()> {
        let staging = safe(&self.lib.root, "downloads")?;
        fs::create_dir_all(&staging)?;
        let tmp = tempfile::tempdir_in(&staging)?;
        let file = tmp.path().join("download");
        let name = dest.file_name().and_then(|s| s.to_str()).context(INVALID)?;
        self.tx
            .fetch(pin, &self.lib.root, &file, self.options, |mut event| {
                event["id"] = pin["sha256"].clone();
                event["name"] = json!(name);
                (self.progress)(event)
            })?;
        self.tx.check()?;
        (self.progress)(
            json!({"id":pin["sha256"],"name":name,"stage":"verify","loaded":pin["size"],"total":pin["size"]}),
        );
        let parent = dest.parent().context(INVALID)?;
        storage::verify_parents(parent)?;
        fs::create_dir_all(parent)?;
        self.tx.check()?;
        replace::publish_file(&file, dest)?;
        ensure!(valid(dest, pin), "组件在写入后被移除：{}", parent.display());
        Ok(())
    }
    fn archive(
        &mut self,
        pin: &Value,
        name: &str,
        opti: bool,
        source: Option<&Path>,
    ) -> Result<PathBuf> {
        self.tx.check()?;
        let filename = format!("{name}.zip");
        let zip = safe(&self.lib.profile, &format!("components/{filename}"))?;
        if !valid(&zip, pin) {
            let local = if opti {
                source
                    .map(Path::to_owned)
                    .or_else(|| optiscaler::library_archive(&self.lib.profile, pin))
            } else {
                [&self.lib.payload, &self.lib.bundled]
                    .into_iter()
                    .filter_map(|d| safe(d, &format!("enhanced/components/{filename}")).ok())
                    .find(|f| valid(f, pin))
            };
            if let Some(local) = local {
                checked_copy(&local, &zip, pin)?
            } else {
                self.download(pin, &zip)?;
            }
        }
        self.tx.check()?;
        ensure!(valid(&zip, pin), INVALID);
        Ok(zip)
    }
    fn simple(&mut self, kind: &str) -> Result<PathBuf> {
        let (pin, name) = match kind {
            "dgvoodoo" => (&*DGVOODOO, format!("dgVoodoo2-{}", s(&DGVOODOO["version"]))),
            "lumenite" => (
                &*LUMENITE,
                format!("LumeniteFX-{}", &s(&LUMENITE["commit"])[..8]),
            ),
            _ => bail!(UNKNOWN),
        };
        let base = safe(&self.lib.profile, &format!("components/{name}"))?;
        let hash = s(&pin["sha256"]);
        if kind == "lumenite"
            && base.join(".verified").is_file()
            && proof::valid(&base, hash, &[])
            && shaders(&base)?
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_WRITE_ATTRIBUTES,
            };
            if let Ok(dir) = fs::File::options()
                .access_mode(FILE_WRITE_ATTRIBUTES)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&base)
            {
                let _ = dir.set_modified(std::time::SystemTime::now());
            }
            return Ok(base);
        }
        let zip = self.archive(pin, &name, false, None)?;
        let tmp = tempfile::Builder::new()
            .prefix("extract-")
            .tempdir_in(base.parent().context(INVALID)?)?;
        archive::unpack(&zip, tmp.path(), &self.tx.stop)?;
        ensure!(storage::sha256(&zip)? == hash, INVALID);
        if kind == "lumenite" {
            ensure!(shaders(tmp.path())?, "LumeniteFX archive layout is invalid");
            storage::atomic_write(&tmp.path().join(".verified"), hash.as_bytes(), true)?;
        }
        proof::save(tmp.path(), hash, &[])?;
        self.tx.check()?;
        swap(tmp, &base)?;
        Ok(base)
    }

    fn companion(&mut self, base: &Path, old: &Path, companion: &Value) -> Result<()> {
        let (plan, license) = companion_plan(companion)?;
        let cache = Cache::new(self.lib);
        let out = safe(base, "OptiScaler/streamline")?;
        fs::create_dir_all(&out)?;
        for dir in [base, old] {
            let zip = safe(dir, "private-streamline.zip")?;
            if companion["sha256"].is_string()
                && storage::sha256(&zip).is_ok_and(|sha| companion["sha256"] == sha)
            {
                archive::unpack(&zip, &out, &self.tx.stop)?;
                return Ok(());
            }
        }
        let candidates = cache.candidates();
        let mut extracted = None;
        for (direct, pin, pack, source) in plan {
            self.tx.check()?;
            let rel = s(&pin["path"]);
            let dest = safe(base, rel)?;
            if valid(&dest, pin) {
                continue;
            }
            if let Some(local) = safe(old, rel)
                .ok()
                .filter(|p| valid(p, pin))
                .or_else(|| candidates.find(source))
                .or_else(|| {
                    safe(&self.lib.bundled, s(&source["path"]))
                        .ok()
                        .filter(|p| valid(p, pin))
                })
                .or_else(|| donor(self.lib, pin))
            {
                checked_copy(&local, &dest, pin)?;
            } else if direct {
                let mut asset = source.clone();
                asset["url"] = pack["direct"][s(&source["path"])].clone();
                self.download(&asset, &dest)?;
            } else {
                if extracted.is_none() {
                    let name = s(&pack["archive"]);
                    let zip = safe(base, name)?;
                    if !valid(&zip, pack) {
                        if let Ok(old_file) = safe(old, name)
                            && valid(&old_file, pack)
                        {
                            checked_copy(&old_file, &zip, pack)?
                        } else {
                            self.download(pack, &zip)?
                        }
                    }
                    let dir = tempfile::tempdir_in(base)?;
                    archive::unpack(&zip, dir.path(), &self.tx.stop)?;
                    extracted = Some(dir);
                }
                let src = safe(
                    extracted.as_ref().unwrap().path(),
                    s(&source["archivePath"]),
                )?;
                checked_copy(&src, &dest, pin)?;
            }
        }
        self.tx.check()?;
        storage::atomic_write(&safe(base, s(&license["path"]))?, NOTICE, true)?;
        Ok(())
    }
    fn opti(&mut self, release: &Value, source: Option<&Path>) -> Result<PathBuf> {
        self.tx.check()?;
        let name = format!("OptiScaler-{}", s(&release["version"]));
        let base = safe(&self.lib.profile, &format!("components/{name}"))?;
        if release["layout"]["files"].is_array()
            && optiscaler::verify_cache(&base, release, "cache")?
        {
            return Ok(base);
        }
        let zip = self.archive(release, &name, true, source)?;
        let tmp = tempfile::Builder::new()
            .prefix("extract-")
            .tempdir_in(base.parent().context(INVALID)?)?;
        archive::unpack(&zip, tmp.path(), &self.tx.stop)?;
        ensure!(valid(&zip, release), INVALID);
        let companion = &release["layout"]["streamline"];
        if companion.is_object() && companion["embedded"] != true {
            self.companion(tmp.path(), &base, companion)?;
        }
        if release["licenseUrl"].is_string() {
            let name = "OptiScaler-GPL-3.0.txt";
            let file = safe(tmp.path(), name)?;
            let license =
                json!({"url":release["licenseUrl"],"sha256":release["licenseHash"],"size":35149});
            if !valid(&file, &license) {
                if let Ok(old) = safe(&base, name)
                    && valid(&old, &license)
                {
                    checked_copy(&old, &file, &license)?
                } else if self.download(&license, &file).is_err() {
                    self.tx.check()?;
                    self.raw_license(&file, &license)?;
                }
            }
        }
        self.tx.check()?;
        optiscaler::verify_cache(tmp.path(), release, "prepare")?;
        self.tx.check()?;
        swap(tmp, &base)?;
        Ok(base)
    }
    fn raw_license(&self, dest: &Path, pin: &Value) -> Result<()> {
        const URL: &str =
            "https://api.github.com/repos/Dagherbou/OptiScaler_DLSSNR/contents/LICENSE?ref=393e070";
        let mut rx = self.tx.receiver();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        rt.block_on(async {
            self.tx.check()?;
            let request = async {
                let client = reqwest::Client::builder()
                    .user_agent("NeuralFrame")
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(25))
                    .build()?;
                let mut resp = client
                    .get(URL)
                    .header("Accept", "application/vnd.github.raw+json")
                    .send()
                    .await?
                    .error_for_status()?;
                let mut data = Vec::new();
                while let Some(chunk) = resp.chunk().await? {
                    ensure!(data.len() + chunk.len() <= 35149, INVALID);
                    data.extend_from_slice(&chunk);
                }
                ensure!(
                    data.len() == 35149 && crate::components::hash(&data) == pin["sha256"],
                    INVALID
                );
                storage::atomic_write(dest, &data, true)?;
                Ok(())
            };
            tokio::select! {r=request=>r,_=rx.changed()=>self.tx.check()}
        })
    }
}

type CompanionFile<'a> = (bool, &'a Value, &'static Value, &'static Value);
fn companion_plan(companion: &Value) -> Result<(Vec<CompanionFile<'_>>, &Value)> {
    const BAD: &str = "私有运行库版本或许可文件与清单不一致。";
    let files = rows(&companion["files"]);
    ensure!(files.len() == 7, BAD);
    let mut plan = Vec::new();
    let entry = |name: &str| {
        files
            .iter()
            .find(|e| e["path"] == format!("OptiScaler/streamline/{name}"))
            .context(BAD)
    };
    let license = entry("RTXFG-Streamline-LICENSE.txt")?;
    ensure!(
        license["size"] == NOTICE.len() && license["sha256"] == crate::components::hash(NOTICE),
        BAD
    );
    for name in PRIVATE {
        let pin = entry(name)?;
        let direct = !name.starts_with("sl.");
        let pack = crate::components::pack(if direct {
            "sm86-native-fg"
        } else {
            "sm86-native-streamline"
        })
        .context(BAD)?;
        let source = rows(&pack["files"])
            .iter()
            .find(|f| s(&f["path"]).rsplit('/').next() == Some(name))
            .context(BAD)?;
        ensure!(
            source["size"] == pin["size"] && source["sha256"] == pin["sha256"],
            BAD
        );
        plan.push((direct, pin, pack, source))
    }
    Ok((plan, license))
}
pub fn validate_companion(companion: &Value) -> bool {
    companion_plan(companion).is_ok()
}

fn shaders(root: &Path) -> Result<bool> {
    Ok(fs::read_dir(root)?
        .flatten()
        .any(|e| e.path().join("Shaders").is_dir()))
}
fn donor(lib: &Library, pin: &Value) -> Option<PathBuf> {
    optiscaler::releases()
        .iter()
        .filter(|r| r["layout"]["streamline"]["embedded"] == true)
        .find_map(|release| {
            let mut matches = rows(&release["layout"]["files"])
                .iter()
                .filter(|e| e["path"] == pin["path"]);
            let e = matches.next()?;
            if matches.next().is_some()
                || e["size"] != pin["size"]
                || e["sha256"] != pin["sha256"]
                || (e.get("to").is_some() && e["to"] != e["path"])
            {
                return None;
            }
            safe(
                &lib.profile,
                &format!(
                    "components/OptiScaler-{}/{}",
                    s(&release["version"]),
                    s(&pin["path"])
                ),
            )
            .ok()
            .filter(|p| valid(p, pin))
        })
}
pub fn prepare_opti(
    lib: &Library,
    release: &Value,
    source: Option<&Path>,
    tx: &Transfer,
    options: &Value,
    mut progress: impl FnMut(Value),
) -> Result<PathBuf> {
    Preparation {
        lib,
        tx,
        options,
        progress: &mut progress,
    }
    .opti(release, source)
}
pub fn prepare_addon(
    lib: &Library,
    dependency: &str,
    tx: &Transfer,
    options: &Value,
    mut progress: impl FnMut(Value),
) -> Result<PathBuf> {
    tx.check()?;
    if let Some(version) = dependency.strip_prefix("optiscaler:") {
        let release = optiscaler::checked_release(&lib.profile, version)?;
        ensure!(release["version"] == version, UNKNOWN);
        return prepare_opti(lib, &release, None, tx, options, progress);
    }
    Preparation {
        lib,
        tx,
        options,
        progress: &mut progress,
    }
    .simple(dependency)
}
