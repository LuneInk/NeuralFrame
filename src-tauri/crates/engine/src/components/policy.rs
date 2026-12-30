//! Per-game version selection. Untrusted legacy entries are ignored on read,
//! new selections are strictly validated. A pending preset only becomes live
//! when both its local marker and the game transaction indicate a commit.
use super::*;
const INVALID: &str = "无效的组件版本策略";
const CORRUPT: &str = "游戏组件选择记录损坏";
fn plain(v: &Value, n: usize) -> Option<String> {
    let s = v.as_str()?.trim();
    if s.is_empty() || s.chars().any(|c| c < ' ' || c == '\x7f') {
        return None;
    }
    let mut len = 0;
    Some(
        s.chars()
            .take_while(|c| {
                len += c.len_utf16();
                len <= n
            })
            .collect(),
    )
}
fn key(k: &str) -> bool {
    !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
pub fn validate_policy(component: &str, v: &Value) -> Result<Value> {
    ensure!(component.len() <= 64 && key(component), INVALID);
    if v.is_null() {
        return Ok(Value::Null);
    }
    match text(&v["mode"]) {
        "latest" | "recommended" => return Ok(json!({"mode":v["mode"]})),
        "pinned" => (),
        _ => bail!(INVALID),
    }
    let mut fields = ["candidateId", "packageId", "packId", "buildVersion"]
        .into_iter()
        .filter(|&k| v.get(k).is_some());
    let name = fields.next().context(INVALID)?;
    ensure!(
        fields.next().is_none() && (name == "buildVersion") == (component == "optiscaler"),
        INVALID
    );
    let s = match name {
        "packageId" => v[name]
            .as_str()
            .filter(|s| sha(s))
            .map(str::to_ascii_lowercase),
        "candidateId" => plain(&v[name], 256).filter(|s| sha(s)),
        "buildVersion" => {
            plain(&v[name], 100).filter(|s| !s.contains(['\\', '/']) && !s.contains(".."))
        }
        _ => plain(&v[name], 128).filter(|s| {
            s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }),
    }
    .context(INVALID)?;
    let mut result = json!({"mode":"pinned",(name):s});
    for (k, len) in [("version", 100), ("label", 140)] {
        if let Some(s) = plain(&v[k], len) {
            result[k] = s.into()
        }
    }
    Ok(result)
}

pub fn normalize_policies(raw: &Value, selected: &Value, opti: Option<&str>) -> Value {
    let mut policies = json!({});
    for (component, entry) in entries(raw) {
        if let Ok(policy) = validate_policy(component, entry)
            && !policy.is_null()
        {
            policies[component] = policy
        }
    }
    for (component, id) in entries(selected) {
        if key(component)
            && policies[component].is_null()
            && let Some(id) = id.as_str().filter(|s| sha(s))
        {
            policies[component] = json!({"mode":"pinned","packageId":id.to_ascii_lowercase()})
        }
    }
    if policies["optiscaler"].is_null()
        && let Some(build) = opti.filter(|s| !s.is_empty() && *s != "0.2.0-patch1")
        && let Ok(policy) =
            validate_policy("optiscaler", &json!({"mode":"pinned","buildVersion":build}))
    {
        policies["optiscaler"] = policy;
    }
    policies
}
pub fn option_policy(component: &str, option: &str) -> Result<Value> {
    if option.is_empty() {
        return Ok(json!({"mode":"recommended"}));
    }
    if option == "__latest__" {
        return Ok(json!({"mode":"latest"}));
    }
    let (key, s) = if component == "optiscaler" {
        ("buildVersion", option)
    } else if let Some(v) = option.strip_prefix("candidate:") {
        ("candidateId", v)
    } else if let Some(v) = option.strip_prefix("pack:") {
        ("packId", v)
    } else {
        ("packageId", option)
    };
    let entry = json!({"mode":"pinned",(key):s});
    if matches!(key, "buildVersion" | "packId") {
        validate_policy(component, &entry)
    } else {
        Ok(entry)
    }
}
pub fn merge_policies(
    base: &Value,
    selected: &Value,
    choices: &Value,
    patch: &Value,
) -> Result<Value> {
    let mut data = base.as_object().cloned().unwrap_or_default();
    for (component, id) in entries(choices) {
        if text(id).is_empty() {
            data.remove(component);
        } else {
            data.insert(component.clone(), json!({"mode":"pinned","packageId":id}));
        }
    }
    for (component, entry) in entries(patch) {
        ensure!(definitions().get(component).is_some(), INVALID);
        let policy = validate_policy(component, entry)?;
        if !policy.is_null() && policy["mode"] != "recommended" {
            data.insert(component.clone(), policy);
        } else if !text(&selected[component]).is_empty() || component == "optiscaler" {
            data.insert(component.clone(), json!({"mode":"recommended"}));
        } else {
            data.remove(component);
        }
    }
    Ok(Value::Object(data))
}
pub fn marker(dir: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        id.len() == 36
            && id
                .as_bytes()
                .iter()
                .enumerate()
                .all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) {
                    *c == b'-'
                } else {
                    c.is_ascii_hexdigit()
                }),
        CORRUPT
    );
    safe(
        dir,
        &format!("_DLSS5_Backup/.transactions/{id}/preset-committed.json"),
    )
}

impl Library {
    pub fn profile_file(&self, dir: &Path) -> Result<PathBuf> {
        ensure!(dir.is_absolute() && dir.is_dir(), "无效的游戏目录");
        safe(&self.root, &format!("games/{}.json", hash(path_key(dir))))
    }
    pub fn game_profile(&self, dir: &Path) -> Result<Value> {
        let file = self.profile_file(dir)?;
        let mut p = read_json(
            &file,
            json!({"schema":1,"dir":std::path::absolute(dir)?,"selected":{},"history":[]}),
        )?;
        ensure!(
            p["schema"] == 1
                && p["dir"]
                    .as_str()
                    .map(Path::new)
                    .is_some_and(|d| d.is_absolute() && path_key(d) == path_key(dir))
                && p["selected"].is_object()
                && p["history"].is_array()
                && p.get("policies").is_none_or(Value::is_object),
            CORRUPT
        );
        if let Some(pending) = p
            .as_object_mut()
            .unwrap()
            .remove("pendingPreset")
            .filter(|v| !v.is_null())
        {
            let id = text(&pending["id"]);
            let file = marker(dir, id)?;
            let transaction = read_json(
                &safe(dir, "_DLSS5_Backup/pending-switch.json")?,
                Value::Null,
            )?;
            if (transaction["folder"] != format!("_DLSS5_Backup/.transactions/{id}")
                || transaction["phase"] == "external-commit")
                && read_json(&file, Value::Null)? == id
            {
                ensure!(pending["selected"].is_object(), CORRUPT);
                p["selected"] = pending["selected"].clone();
                if let Some(v) = pending.get("policies") {
                    p["policies"] = v.clone();
                }
            }
        }
        p["policies"] = normalize_policies(&p["policies"], &p["selected"], None);
        Ok(p)
    }
    pub fn save_policies(&self, dir: &Path, patch: &Value) -> Result<Value> {
        ensure!(patch.is_object(), INVALID);
        let mut p = self.game_profile(dir)?;
        p["policies"] = merge_policies(&p["policies"], &p["selected"], &Value::Null, patch)?;
        write_json(&self.profile_file(dir)?, &p)?;
        Ok(json!({"ok":true,"policies":p["policies"]}))
    }
    pub fn clear_selection(&self, dir: &Path) -> Result<usize> {
        let mut p = self.game_profile(dir)?;
        let count = entries(&p["selected"])
            .map(|(k, _)| k)
            .chain(
                entries(&p["policies"])
                    .filter(|(_, v)| v["mode"] != "recommended")
                    .map(|(k, _)| k),
            )
            .collect::<HashSet<_>>()
            .len();
        if count > 0 || p["policies"] != json!({}) {
            p["selected"] = json!({});
            p["policies"] = json!({});
            write_json(&self.profile_file(dir)?, &p)?;
        }
        Ok(count)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_selections_follow_only_a_committed_marker() {
        let root = tempfile::tempdir().unwrap();
        let game = root.path().join("游戏");
        fs::create_dir(&game).unwrap();
        let library = Library::new(root.path(), root.path());
        let id = "57a318ab-e061-42b7-a1aa-3dc3f4801bb4";
        let mut p = library.game_profile(&game).unwrap();
        let selected = json!({"dlss-nr":"a".repeat(64)});
        p["pendingPreset"] = json!({"id":id,"selected":selected});
        write_json(&library.profile_file(&game).unwrap(), &p).unwrap();
        assert_eq!(library.game_profile(&game).unwrap()["selected"], json!({}));
        let tx = game.join("_DLSS5_Backup/pending-switch.json");
        write_json(
            &tx,
            &json!({"folder":format!("_DLSS5_Backup/.transactions/{id}"),"phase":"running"}),
        )
        .unwrap();
        write_json(&marker(&game, id).unwrap(), &json!(id)).unwrap();
        assert_eq!(library.game_profile(&game).unwrap()["selected"], json!({}));
        fs::remove_file(tx).unwrap();
        assert_eq!(library.game_profile(&game).unwrap()["selected"], selected);
        assert_eq!(
            library.game_profile(&game).unwrap()["policies"]["dlss-nr"]["mode"],
            "pinned"
        );
    }
}
