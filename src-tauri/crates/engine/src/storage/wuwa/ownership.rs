//! RTXManager receipts are untrusted. Bind both members of each legacy swap
//! to the game path, current bytes, and their independently saved originals.
use super::*;

pub(super) const ENGINE_FILES: [&str; 5] = [PROXY, CONTROL, UI, MOD_CONTROL, MOD_UI];

#[derive(Default)]
pub(super) struct Receipt {
    pub present: bool,
    pub valid: bool,
    pub files: HashSet<String>,
    pub record: Value,
    pub hash: Option<String>,
}

pub(super) struct Ownership {
    pub engine: Receipt,
    pub model: Receipt,
    pub signed: HashSet<String>,
    pub hash: Option<String>,
}

#[derive(Default)]
pub(super) struct Link {
    pub linked: bool,
    pub matches: bool,
    pub broken: bool,
}

#[derive(Default)]
pub(super) struct Legacy {
    pub engine: Link,
    pub model: Link,
    pub control_only: bool,
    pub control_valid: bool,
    pub tracked: bool,
}

pub(super) fn has_digest(tx: &Transaction, path: &Path, value: &Value) -> bool {
    journal::valid_hash(value)
        && tx.is_file(path)
        && tx.digest(path).is_ok_and(|hash| *value == hash)
}

fn correct_targets(bin: &Path, record: &Value) -> bool {
    for (names, expected) in [
        (
            &["game_exe", "gameExe", "exe", "game"][..],
            bin.join("Client-Win64-Shipping.exe"),
        ),
        (
            &[
                "directory",
                "game_dir",
                "gameDir",
                "install_dir",
                "installDir",
            ][..],
            bin.to_owned(),
        ),
    ] {
        for name in names {
            if let Some(value) = record.get(*name) {
                let path = Path::new(text(value));
                if !path.is_absolute()
                    || components::path_key(path) != components::path_key(&expected)
                {
                    return false;
                }
            }
        }
    }
    true
}

fn receipt(tx: &Transaction, bin: &Path, rel: &str, protected: &[&str]) -> Result<Receipt> {
    let path = child(bin, rel)?;
    let limit = if rel == ENGINE_RECEIPT { 65536 } else { 16384 };
    if !tx.exists(&path) {
        return Ok(Receipt::default());
    }
    let mut files = HashSet::from([key(&path)]);
    for name in protected {
        files.insert(key(&child(bin, name)?));
    }
    let mut result = Receipt {
        present: true,
        files,
        ..Default::default()
    };
    if !tx.is_file(&path)
        || tx
            .effective(&path)
            .is_some_and(|p| p.metadata().is_ok_and(|m| m.len() > limit))
    {
        return Ok(result);
    }
    if let Ok(bytes) = tx.read(&path)
        && bytes.len() <= limit as usize
        && let Ok(data) = serde_json::from_slice::<Value>(&bytes)
        && data.is_object()
    {
        result.hash = Some(components::hash(&bytes));
        result.record = data;
    }
    Ok(result)
}

fn add_name(bin: &Path, files: &mut HashSet<String>, name: &str) -> bool {
    if !name.contains(['/', '\\'])
        && let Ok(path) = child(bin, name)
    {
        files.insert(key(&path));
        return true;
    }
    false
}

impl Ownership {
    pub fn inspect(tx: &Transaction, bin: &Path) -> Result<Self> {
        let proxy = child(bin, PROXY)?;
        let hash = tx.digest(&proxy).ok();
        let mut signed = HashSet::new();
        if hash.as_deref().is_some_and(|h| SIGNED.contains(&h)) {
            for name in ENGINE_FILES {
                signed.insert(key(&child(bin, name)?));
            }
        }
        let mut engine = receipt(tx, bin, ENGINE_RECEIPT, &ENGINE_FILES)?;
        let r = &engine.record;
        if r.is_object() {
            let mut valid = true;
            for name in r["hashes"].as_object().into_iter().flat_map(|o| o.keys()) {
                valid &= add_name(bin, &mut engine.files, name);
            }
            let proxies = if r["proxies"].is_null() {
                std::slice::from_ref(&r["proxy"])
            } else {
                rows(&r["proxies"])
            };
            for name in proxies {
                add_name(bin, &mut engine.files, text(name));
            }
            engine.valid = valid
                && r.get("schema").is_none_or(|v| *v == 3)
                && correct_targets(bin, r)
                && r["backend"] == "rtx40mfg"
                && !proxies.is_empty()
                && proxies.iter().all(|name| *name == PROXY)
                && hash.as_ref().is_some_and(|h| r["hashes"][PROXY] == *h);
        }
        let mut model = receipt(tx, bin, MODEL_RECEIPT, &[MODEL, CONTROL, MOD_CONTROL])?;
        let r = &model.record;
        if r.is_object() {
            model.valid = r["schema"] == 1
                && r["game"].is_string()
                && r["directory"].is_string()
                && correct_targets(bin, r)
                && has_digest(tx, &child(bin, MODEL)?, &r["installed"])
                && (r["previous"].is_null() || journal::valid_hash(&r["previous"]))
                && (r["original"].is_null()
                    || has_digest(tx, &child(bin, MODEL_ORIGINAL)?, &r["original"]));
        }
        Ok(Self {
            engine,
            model,
            signed,
            hash,
        })
    }

    pub fn owns(&self, name: &str, tracked: bool) -> bool {
        self.engine.files.contains(name)
            || self.model.files.contains(name)
            || (!tracked && self.signed.contains(name))
    }
}

pub(super) fn tracked<'a>(
    tx: &Transaction,
    manifest: &'a Value,
    path: &Path,
) -> (bool, Option<&'a Value>) {
    let name = key(path);
    let matches = |value: &Value| tx.safe(text(value)).is_ok_and(|p| key(&p) == name);
    (
        rows(&manifest["added"]).iter().any(matches),
        rows(&manifest["replaced"])
            .iter()
            .find(|r| matches(&r["rel"])),
    )
}

fn original_ok(tx: &Transaction, manifest: &Value, entry: &Value, hash: Option<&Value>) -> bool {
    let Ok(backup) = original_path(tx.root(), manifest, text(&entry["rel"])) else {
        return false;
    };
    if let Some(hash) = hash {
        entry.get("originalSha256").is_none_or(|h| h == hash) && has_digest(tx, &backup, hash)
    } else {
        tx.is_file(&backup)
            && entry
                .get("originalSha256")
                .is_none_or(|h| has_digest(tx, &backup, h))
    }
}

fn linkage(tx: &Transaction, manifest: &Value, bin: &Path, proxy: bool) -> Result<Link> {
    let (name, receipt, swap, before, after) = if proxy {
        (
            PROXY,
            ENGINE_RECEIPT,
            &manifest["rtxProxySwap"],
            "proxyBefore",
            "proxyAfter",
        )
    } else {
        (
            MODEL,
            MODEL_RECEIPT,
            &manifest["rtxModelSwap"],
            "modelBefore",
            "modelAfter",
        )
    };
    if !swap.is_object()
        || ![before, "receiptBefore", after, "receiptAfter"]
            .iter()
            .all(|name| journal::valid_hash(&swap[*name]))
        || (proxy
            && manifest["mfgLoader"].is_object()
            && manifest["mfgLoader"]["sha256"] != swap[after])
    {
        return Ok(Link::default());
    }
    let a = child(bin, name)?;
    let b = child(bin, receipt)?;
    let (false, Some(item_a)) = tracked(tx, manifest, &a) else {
        return Ok(Link::default());
    };
    let (false, Some(item_b)) = tracked(tx, manifest, &b) else {
        return Ok(Link::default());
    };
    let matches = has_digest(tx, &a, &swap[after]) && has_digest(tx, &b, &swap["receiptAfter"]);
    let linked = original_ok(tx, manifest, item_a, Some(&swap[before]))
        && original_ok(tx, manifest, item_b, Some(&swap["receiptBefore"]));
    Ok(Link {
        matches,
        linked,
        broken: matches && !linked,
    })
}

pub(super) fn legacy(
    tx: &Transaction,
    manifest: &Value,
    bin: &Path,
    owners: &Ownership,
) -> Result<Legacy> {
    if manifest["route"] != "wuwa-proxy"
        || manifest["version"] != 1
        || !manifest["added"].is_array()
        || !manifest["replaced"].is_array()
        || original_path(tx.root(), manifest, PROXY).is_err()
        || key(&tx.safe(text(&manifest["game"]["exe"]))?)
            != key(&bin.join("Client-Win64-Shipping.exe"))
    {
        return Ok(Legacy::default());
    }
    let engine = linkage(tx, manifest, bin, true)?;
    let model = linkage(tx, manifest, bin, false)?;
    let control = child(bin, CONTROL)?;
    let control_valid = match tracked(tx, manifest, &control) {
        (true, None) => true,
        (false, Some(entry)) => original_ok(tx, manifest, entry, None),
        _ => false,
    };
    let proxy_entry = tracked(tx, manifest, &child(bin, PROXY)?);
    let receipt_entry = tracked(tx, manifest, &child(bin, ENGINE_RECEIPT)?);
    let ours = owners
        .hash
        .as_ref()
        .is_some_and(|hash| manifest["mfgLoader"]["sha256"] == *hash);
    let control_only = manifest["rtxProxySwap"].is_null()
        && owners.engine.valid
        && matches!(proxy_entry, (false, None))
        && matches!(receipt_entry, (false, None))
        && ours
        && control_valid
        && has_digest(tx, &control, &manifest["rtxControlHash"]);
    let tracked =
        (engine.linked && engine.matches && (!owners.engine.present || owners.engine.valid))
            || (!owners.engine.present && matches!(proxy_entry, (true, None)) && ours);
    Ok(Legacy {
        engine,
        model,
        control_only,
        control_valid,
        tracked,
    })
}
