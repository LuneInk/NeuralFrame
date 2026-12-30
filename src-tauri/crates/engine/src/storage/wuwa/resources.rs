use super::*;
use md5::{Digest, Md5};
use std::io::Read;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
};

pub struct DirectoryLock(HANDLE);
impl Drop for DirectoryLock {
    fn drop(&mut self) {
        // SAFETY: returned only after acquiring this handle on the calling
        // thread. Raw handles are !Send, keeping release on the owner thread.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

pub fn lock_directory(bin: &Path) -> Result<DirectoryLock> {
    let name = format!(
        r"Local\RTXFG-v3-{}",
        components::hash(components::path_key(bin))
    );
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    // SAFETY: default security descriptor and NUL-terminated local name.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
    if handle.is_null() {
        return Err(fail("未能取得 RTXManager 的游戏写入锁。"));
    }
    // SAFETY: handle is an owned, valid mutex until the transfer to the guard.
    let result = unsafe { WaitForSingleObject(handle, 0) };
    if matches!(result, WAIT_OBJECT_0 | WAIT_ABANDONED) {
        return Ok(DirectoryLock(handle));
    }
    // SAFETY: no guard owns this handle on the failure path.
    unsafe {
        CloseHandle(handle);
    }
    Err(fail(if result == WAIT_TIMEOUT {
        "RTXManager 正在操作此游戏，请等它完成后再应用。"
    } else {
        "未能取得 RTXManager 的游戏写入锁。"
    }))
}

pub fn lock_game(root: &Path) -> Result<Option<DirectoryLock>> {
    let Some(game) = game_root(root, &root.join("Client-Win64-Shipping.exe")) else {
        return Ok(None);
    };
    let bin = child(&game, "Client/Binaries/Win64")?;
    if child(&bin, MODEL_RECEIPT)?.exists() || child(&bin, ENGINE_RECEIPT)?.exists() {
        return Ok(Some(lock_directory(&bin)?));
    }
    Ok(None)
}

pub(super) fn resources(root: &Path) -> Result<Option<HashMap<String, Value>>> {
    let file = child(root, INDEX)?;
    let data = match fs::read_to_string(&file) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(fail(
                "无法读取鸣潮资源清单，请检查文件权限；未修改游戏文件。",
            ));
        }
    };
    let invalid = || fail("鸣潮资源清单格式无效，无法确认受保护文件；请用对应渠道启动器校验游戏。");
    let list: Value =
        serde_json::from_str(data.trim_start_matches('\u{feff}')).map_err(|_| invalid())?;
    if rows(&list["resource"]).is_empty() {
        return Err(invalid());
    }
    let mut index = HashMap::new();
    for item in rows(&list["resource"]) {
        let name = text(&item["dest"]);
        let hash = text(&item["md5"]);
        if name.is_empty()
            || name.starts_with(['/', '\\'])
            || name.contains([':', '\0'])
            || name.split(['/', '\\']).any(|part| part == "..")
            || hash.len() != 32
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || item["size"]
                .as_u64()
                .is_none_or(|n| n > 9_007_199_254_740_991)
        {
            return Err(invalid());
        }
        let file = root.join(journal::normalize(name).map_err(|_| invalid())?);
        index.insert(key(&file), item.clone());
    }
    Ok(Some(index))
}

/// The launcher's LocalGameResources.json publishes legacy MD5 checksums.
/// Only use them to recognize original game files. Deployment fingerprints
/// and all ownership records use the independent SHA-256 checks.
pub(super) fn matches_resource(tx: &Transaction, path: &Path, item: &Value) -> Result<bool> {
    let Some(source) = tx.effective(path) else {
        return Ok(false);
    };
    let mut input = fs::File::open(source)?;
    if item["size"] != input.metadata()?.len() {
        return Ok(false);
    }
    let mut digest = Md5::new();
    let mut buf = vec![0; 1024 * 1024];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(format!("{:x}", digest.finalize()).eq_ignore_ascii_case(text(&item["md5"])))
}

pub(super) fn addons(bin: &Path) -> Result<HashSet<String>> {
    [
        PROXY,
        CONTROL,
        MOD_CONTROL,
        MODEL,
        "MFG-Unlocker-LICENSE.txt",
        MODEL_RECEIPT,
        UI,
        MOD_UI,
        ENGINE_RECEIPT,
    ]
    .into_iter()
    .map(|name| Ok(key(&child(bin, name)?)))
    .collect()
}
