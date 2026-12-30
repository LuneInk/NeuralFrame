//! Delta's per-executable runtime cache. Never delete a foreign or modified
//! cache member, even if the adjacent game still has a valid deployment.
#[cfg(test)]
mod tests;

use super::*;
use std::sync::LazyLock;

struct Cache {
    exe: PathBuf,
    id: String,
    folder: PathBuf,
    owner: PathBuf,
}
impl Cache {
    fn new(exe: &Path) -> Result<Self> {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .context("无法定位三角洲运行库缓存。")?;
        Self::at(&local, exe)
    }
    fn at(local: &Path, exe: &Path) -> Result<Self> {
        let id = hash(key(exe))[..32].to_owned();
        let folder = child(local, &format!("RTXFG-Delta4X/games/{id}"))?;
        let owner = child(&folder, "owner.json")?;
        Ok(Self {
            exe: exe.to_owned(),
            id,
            folder,
            owner,
        })
    }
    fn read(&self) -> Result<Value> {
        if !self.owner.try_exists()? {
            return Ok(Value::Null);
        }
        let meta = self.owner.symlink_metadata()?;
        ensure!(
            meta.is_file() && meta.len() <= 8192,
            "三角洲缓存归属记录无效。"
        );
        let record: Value = serde_json::from_slice(&fs::read(&self.owner)?)?;
        ensure!(
            record["schema"] == 1
                && record["id"] == self.id
                && key(Path::new(text(&record["exe"]))) == key(&self.exe),
            "三角洲缓存已由其他游戏使用。"
        );
        Ok(record)
    }
    fn empty(&self) -> Result<bool> {
        Ok(!self.folder.try_exists()? || fs::read_dir(&self.folder)?.next().is_none())
    }

    fn owned_by(&self, record: &Value, strict: bool) -> Result<bool> {
        let matches = record["id"] == self.id;
        let owner = if matches { self.read()? } else { Value::Null };
        if owner["manager"] == "NeuralFrame" {
            return Ok(true);
        }
        ensure!(
            !strict || (matches && owner.is_null() && self.empty()?),
            JournalError::Interrupted("errBackendRecovery".into())
        );
        Ok(false)
    }
}

pub fn register(tx: &mut Transaction, exe: &Path) -> Result<Value> {
    tx.relative(exe)?;
    let cache = Cache::new(exe)?;
    let owner = cache.read()?;
    if owner.is_object() {
        return Ok(json!({"id":cache.id,"owned":owner["manager"]=="NeuralFrame"}));
    }
    ensure!(cache.empty()?, "三角洲缓存目录有未登记的文件，请先核对。");
    let receipt =
        serde_json::to_vec(&json!({"schema":1,"id":cache.id,"exe":exe,"manager":"NeuralFrame"}))?;
    let result = json!({"id":cache.id,"owned":true});
    if tx.preview() {
        tx.preview_external(&cache.owner, None, Some(&receipt))?;
    } else {
        let name = key(&cache.owner);
        tx.defer_external(&name, None, move || {
            let again = Cache::new(&cache.exe).map_err(into_journal)?;
            if again.read().map_err(into_journal)?["manager"] == "NeuralFrame" {
                return Ok(());
            }
            if again.id != cache.id
                || again.folder != cache.folder
                || !again.empty().map_err(into_journal)?
            {
                return Err(JournalError::Unsafe);
            }
            journal::ensure_parent(&again.owner)?;
            super::super::replace::write_exclusive(&again.owner, &receipt)?;
            Ok(())
        })?;
    }
    Ok(result)
}
fn owned(root: &Path, manifest: &Value, strict: bool) -> Result<Option<Cache>> {
    let record = &manifest["graphicsRoute"]["deltaCache"];
    if manifest["route"] != "sm86-delta" || record["owned"] != true {
        return Ok(None);
    }
    let cache = Cache::new(&child(root, text(&manifest["game"]["exe"]))?)?;
    Ok(cache.owned_by(record, strict)?.then_some(cache))
}
pub fn check(root: &Path, manifest: &Value, strict: bool) -> Result<()> {
    owned(root, manifest, strict).map(|_| ())
}
pub fn detach(tx: &mut Transaction, manifest: &Value, strict: bool) -> Result<()> {
    if let Some(cache) = owned(tx.root(), manifest, strict)? {
        remove_verified_files(tx, &cache)?;
    }
    Ok(())
}

fn remove_verified_files(tx: &mut Transaction, cache: &Cache) -> Result<()> {
    static REVISIONS: LazyLock<Value> = LazyLock::new(|| {
        serde_json::from_str(include_str!(
            "../../../../../../src/core/delta-revisions.json"
        ))
        .expect("built-in Delta revisions")
    });
    for (revision, files) in REVISIONS.as_object().into_iter().flatten() {
        let dir = child(&cache.folder, revision)?;
        if !dir.is_dir() {
            continue;
        }
        for (name, expected) in files.as_object().into_iter().flatten() {
            let path = child(&dir, name)?;
            if !path.try_exists()? {
                continue;
            }
            let meta = path.symlink_metadata()?;
            if meta.is_file() && meta.len() < 8 * 1024 * 1024 && *expected == sha256(&path)? {
                if tx.preview() {
                    tx.preview_external(&path, None, None)?
                } else {
                    remove_owned(&path)?
                }
            }
        }
        if tx.preview() {
            if tx.read_dir(&dir)?.is_empty() {
                tx.preview_external(&dir, None, None)?
            }
        } else {
            remove_empty(&dir)?
        }
    }
    if tx
        .read_dir(&cache.folder)?
        .iter()
        .all(|file| file == &cache.owner)
    {
        if tx.preview() {
            tx.preview_external(&cache.owner, None, None)?
        } else if cache.read()?["manager"] == "NeuralFrame" {
            remove_owned(&cache.owner)?;
            remove_empty(&cache.folder)?;
        }
    }
    Ok(())
}
