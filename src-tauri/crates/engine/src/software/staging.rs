use super::Release;
use crate::{
    components::{digest_id, safe},
    download::{self, Transfer},
    storage,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File},
    io,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, GetDiskFreeSpaceExW,
};

const MIB: u64 = 1024 * 1024;
const INVALID: &str = "更新文件缺失或校验失败，请重新下载";
const CONFLICT: &str = "下载目录已有同名文件，请移走后重试。";

fn check_space(targets: &[(&Path, u64)]) -> Result<()> {
    let mut volumes = HashMap::new();
    for &(dir, bytes) in targets {
        if bytes == 0 {
            continue;
        }
        storage::verify_parents(dir)?;
        fs::create_dir_all(dir)?;
        storage::verify_parents(dir)?;
        let handle = File::options()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)?;
        let volume = storage::replace::file_info(&handle)?.dwVolumeSerialNumber;
        let (_, amount) = volumes.entry(volume).or_insert((dir, 256 * MIB));
        *amount += bytes;
    }
    for (dir, required) in volumes.into_values() {
        let name: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free = 0;
        // SAFETY: name is NUL-terminated. Only the available-to-caller
        // number is requested and the output pointer remains valid.
        if unsafe {
            GetDiskFreeSpaceExW(
                name.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(free >= required, "更新空间不足，请释放磁盘空间后重试。");
    }
    Ok(())
}

// Keep the file locked against modification and replacement from the final
// verification through the explicit user-requested handoff to Windows.
fn verified(path: &Path, asset: &Release) -> Result<Option<File>> {
    storage::verify_parents(path.parent().context(INVALID)?)?;
    let locked = match File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let meta = locked.metadata()?;
    ensure!(
        !storage::is_redirect(&meta)
            && meta.is_file()
            && storage::replace::file_info(&locked)?.nNumberOfLinks == 1,
        INVALID
    );
    if meta.len() != asset.size || storage::sha256(path)? != asset.sha256 {
        return Ok(None);
    }
    Ok(Some(locked))
}

#[derive(Clone)]
pub struct Folders {
    cache: PathBuf,
    downloads: PathBuf,
}
impl Folders {
    pub fn new(profile: &Path, downloads: &Path) -> Self {
        Self {
            cache: profile.join("software-updates"),
            downloads: downloads.join("NeuralFrame"),
        }
    }
    fn location(&self, asset: &Release, background: bool) -> Result<PathBuf> {
        if background {
            safe(&self.cache, &format!("prefetch-{}.verified", asset.sha256))
        } else {
            safe(&self.downloads, &asset.name)
        }
    }
    /// Some(false) is an already verified file in Downloads. Some(true) is
    /// private prefetch data with no executable extension.
    pub fn staged(&self, asset: &Release) -> Result<Option<bool>> {
        for private in [false, true] {
            if verified(&self.location(asset, private)?, asset)?.is_some() {
                return Ok(Some(private));
            }
        }
        Ok(None)
    }
    pub fn sweep(&self, keep: Option<&str>) {
        if storage::verify_parents(&self.cache).is_err() {
            return;
        }
        download::sweep(&self.cache);
        let Ok(entries) = fs::read_dir(&self.cache) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let hash = name
                .strip_prefix("prefetch-")
                .and_then(|s| s.strip_suffix(".verified"));
            let partial = name
                .strip_prefix(".neuralframe-")
                .and_then(|s| s.strip_suffix(".part"));
            let expired = hash.is_some_and(|v| digest_id(v) && Some(v) != keep)
                || partial.is_some_and(|v| v.len() == 36 && uuid::Uuid::try_parse(v).is_ok());
            if expired
                && entry.file_type().is_ok_and(|t| t.is_file())
                && entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(7 * 86400))
                && storage::replace::linked(&entry.path()).is_ok_and(|linked| !linked)
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    pub fn download(
        &self,
        asset: &Release,
        private: bool,
        tx: &Transfer,
        mut notify: impl FnMut(Value),
    ) -> Result<()> {
        self.stage(asset, private, tx, |file| {
            let remote = json!({"url":asset.url,"size":asset.size,"sha256":asset.sha256});
            tx.fetch(&remote, &self.cache, file, &Value::Null, |value| {
                notify(json!({"phase":"download","received":value["loaded"],"total":asset.size}));
            })
        })?;
        notify(json!({"phase":"verified","received":asset.size,"total":asset.size}));
        Ok(())
    }
    pub(super) fn stage(
        &self,
        asset: &Release,
        private: bool,
        tx: &Transfer,
        write: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        tx.check()?;
        let dest = self.location(asset, private)?;
        if verified(&dest, asset)?.is_some() {
            return tx.check();
        }
        ensure!(private || !dest.try_exists()?, CONFLICT);
        let target = dest.parent().context(INVALID)?;
        check_space(&[
            (target, asset.size),
            (
                &self.cache,
                if asset.size >= 8 * MIB { asset.size } else { 0 },
            ),
        ])?;
        tx.check()?;
        let pending = safe(
            target,
            &format!(".neuralframe-{}.part", uuid::Uuid::new_v4()),
        )?;
        write(&pending)?;
        let pending = tempfile::TempPath::try_from_path(pending)?;
        ensure!(verified(&pending, asset)?.is_some(), INVALID);
        tx.check()?;
        if private {
            storage::replace::publish_file(&pending, &dest)?;
        } else {
            pending.persist_noclobber(&dest).context(CONFLICT)?;
        }
        Ok(())
    }
    pub fn open(
        &self,
        asset: &Release,
        private: bool,
        action: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        let dest = self.location(asset, false)?;
        if private {
            let source = self.location(asset, true)?;
            let mut input = verified(&source, asset)?.context(INVALID)?;
            if verified(&dest, asset)?.is_none() {
                ensure!(!dest.try_exists()?, CONFLICT);
                check_space(&[(&self.downloads, asset.size)])?;
                let mut scratch = tempfile::Builder::new()
                    .prefix(".neuralframe-")
                    .suffix(".part")
                    .tempfile_in(&self.downloads)?;
                io::copy(&mut input, &mut scratch)?;
                scratch.as_file().sync_all()?;
                let pending = scratch.into_temp_path();
                ensure!(verified(&pending, asset)?.is_some(), INVALID);
                pending.persist_noclobber(&dest).context(CONFLICT)?;
            }
        }
        let _lock = verified(&dest, asset)?.context(INVALID)?;
        action(&dest)
    }
}
