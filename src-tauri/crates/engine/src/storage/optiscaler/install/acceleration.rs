//! SR/RR acceleration files are optional. Reused files are never claimed
//! by this game, and disabling a feature only removes our own exact bytes.
use super::*;
use crate::{components::Library, storage::transaction::set_installed_hash};

const GROUPS: [(&str, &str); 2] = [("AmpereMfgSrMode", "sr"), ("AmpereMfgRrMode", "rr")];
const PACK: &str = "sm86-043-bugfix2-stock";
const DIGEST: &str = "032735c063d372d52961ca4583d449fa2f800be74d5d6373da3ee9b574bc0860";

fn files(group: &str) -> Result<Vec<&'static Value>> {
    let pack = rows(&runtime::catalog()["packs"])
        .iter()
        .find(|v| v["id"] == PACK && v["sha256"] == DIGEST)
        .ok_or_else(payload_error)?;
    let prefix = format!("dlssg_sm86/{group}/");
    let items = rows(&pack["files"])
        .iter()
        .filter(|f| text(&f["archivePath"]).starts_with(&prefix))
        .collect::<Vec<_>>();
    ensure!(items.len() == 2, payload_error());
    Ok(items)
}
fn path(bin: &Path, item: &Value) -> Result<PathBuf> {
    Ok(child(
        bin,
        &format!("OptiScaler/dlssg_sm86/{}", text(&item["archivePath"])),
    )?)
}
fn supports(version: &str) -> bool {
    build(version).is_some_and(|b| b["capabilities"]["acceleration"] == true)
}
fn gpu(name: &str, driver: &str, rr: bool) -> bool {
    static CARD: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\bRTX\s*(?:20[5-8]0|30[5-9]0)(?:\b|Ti\b|Super\b)").unwrap()
    });
    static DRIVER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^([0-9]{3})(?:\.[0-9]+){0,2}$").unwrap());
    CARD.is_match(name)
        && (!rr
            || DRIVER
                .captures(driver.trim())
                .and_then(|c| c[1].parse::<u16>().ok())
                .is_some_and(|v| v >= 580))
}

pub(super) fn retain(
    tx: &Transaction,
    bin: &Path,
    receipt: &Value,
    version: &str,
) -> Result<Value> {
    let mut retained = json!({});
    if supports(version) && receipt["version"] == version {
        for (_, group) in GROUPS {
            for item in files(group)? {
                let rel = tx.relative(&path(bin, item)?)?;
                if receipt["fixedFiles"][&rel] == item["sha256"] {
                    retained[rel] = item["sha256"].clone();
                }
            }
        }
    }
    Ok(retained)
}

struct Action {
    item: &'static Value,
    dest: PathBuf,
    rel: String,
    source: Option<PathBuf>,
    existing: bool,
    remove: bool,
}
pub(super) fn sync(tx: &mut Transaction, manifest: &mut Value, config: &Value) -> Result<bool> {
    let change = &config["optiSettings"];
    let version = text(&change["version"]);
    if !supports(version) {
        return Ok(false);
    }
    let keys = GROUPS
        .into_iter()
        .filter(|(name, _)| change["values"].get(name).is_some())
        .collect::<Vec<_>>();
    if keys.is_empty() {
        return Ok(false);
    }
    ensure!(
        manifest["optiscaler"]["version"] == version,
        conflict("SR/RR 加速组件清单与宿主不匹配。")
    );
    let bin = Path::new(text(&config["exePath"]))
        .parent()
        .ok_or(JournalError::Unsafe)?;
    let disabling = |field: &str| change["values"][field] == "Off";
    if keys.iter().any(|(field, _)| !disabling(field)) {
        let rr = keys
            .iter()
            .any(|(field, group)| *group == "rr" && !disabling(field));
        ensure!(
            crate::hardware::gpu_info()
                .iter()
                .any(|(name, driver)| gpu(name, driver, rr)),
            rejected(
                "errOptiAccelGpu",
                "SR/RR 加速仅支持 Windows 上的 RTX 20 / 30 系列，RR 需要 580 或更新的驱动。"
            )
        );
        for item in rows(&release_for(version)["layout"]["files"]) {
            let rel = text(&item["path"]);
            if rel.starts_with("OptiScaler/dlssg_sm86/") && !rel.ends_with(".ini") {
                ensure!(
                    matches_staged(tx, &child(bin, rel)?, item),
                    conflict("OptiScaler 私有 sm86 文件缺失或已修改。")
                );
            }
        }
    }
    if !manifest["optiscaler"]["fixedFiles"].is_object() {
        manifest["optiscaler"]["fixedFiles"] = json!({});
    }
    let mut actions = Vec::new();
    for (field, group) in keys {
        let remove = disabling(field);
        for item in files(group)? {
            let dest = path(bin, item)?;
            let rel = tx.relative(&dest)?;
            let owned = rows(&manifest["added"]).iter().any(|v| v == &rel)
                && manifest["optiscaler"]["fixedFiles"][&rel] == item["sha256"];
            if remove && !owned {
                continue;
            }
            let existing = tx.exists(&dest);
            if existing && !matches_staged(tx, &dest, item) {
                return Err(conflict(format!("OptiScaler 配套文件已被修改：{rel}")));
            }
            if !remove && existing {
                tx.purpose(&dest, if owned { "optional" } else { "reuse" });
                continue;
            }
            actions.push(Action {
                item,
                dest,
                rel,
                source: None,
                existing,
                remove,
            });
        }
    }
    if actions.is_empty() {
        return Ok(false);
    }
    if actions.iter().any(|a| !a.remove) {
        let lib = Library::new(
            Path::new(text(&config["userDataDir"])),
            Path::new(text(&config["resources"])),
        );
        runtime::Cache::new(&lib)
            .require(&json!({"kind":"optiscaler-acceleration","route":"optiscaler"}))?;
        let payload = Path::new(text(&config["payloadDir"]));
        ensure!(payload.is_absolute(), payload_error());
        for action in actions.iter_mut().filter(|a| !a.remove) {
            let source = child(payload, text(&action.item["path"]))?;
            ensure!(matches(&source, action.item), payload_error());
            action.source = Some(source);
        }
    }
    for Action {
        item,
        dest,
        rel,
        source,
        existing,
        remove,
    } in actions
    {
        tx.purpose(&dest, "optional");
        if remove {
            let before = if existing {
                &item["sha256"]
            } else {
                &Value::Null
            };
            tx.track_before_write(
                manifest,
                &dest,
                &json!({"kind":"optiscaler","expectedBefore":before}),
                None,
            )?;
            tx.guarded_remove(&dest, before)?;
            manifest["added"]
                .as_array_mut()
                .ok_or(JournalError::Invalid)?
                .retain(|v| v != &rel);
            manifest["optiscaler"]["fixedFiles"]
                .as_object_mut()
                .ok_or(JournalError::Invalid)?
                .shift_remove(&rel);
            set_installed_hash(manifest, &rel, None);
        } else {
            ensure!(
                !tx.exists(&dest),
                conflict(format!("OptiScaler 配套文件已变化：{rel}"))
            );
            tx.copy_tracked(
                manifest,
                &source.ok_or_else(payload_error)?,
                &dest,
                &json!({"kind":"optiscaler","fixedSource":true,"expectedBefore":null}),
            )?;
            ensure!(matches_staged(tx, &dest, item), payload_error());
            manifest["optiscaler"]["fixedFiles"][rel] = item["sha256"].clone();
        }
    }
    tx.save_manifest(manifest)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn acceleration_is_bound_to_the_pinned_host_and_supported_hardware() {
        for (_, group) in GROUPS {
            assert_eq!(files(group).unwrap().len(), 2);
        }
        assert!(gpu("RTX 3060Ti", "580.99", true));
        assert!(gpu("RTX 2080 SUPER", "", false));
        assert!(!gpu("RTX 3060", "579.99", true));
        assert!(!gpu("RTX 4090", "617.12", false));
        assert!(!gpu("RTX 30601", "617.12", false));
    }
}
