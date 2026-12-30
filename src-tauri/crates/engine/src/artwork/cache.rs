use crate::library::key_for;
use icu_normalizer::ComposingNormalizer;
use serde_json::{Value, json};
use std::{path::Path, time::SystemTime};
use url::Url;
pub const RULES: u64 = 5;
const RETRY: u64 = 10 * 60 * 1000;
const REFRESH: u64 = 24 * 60 * 60 * 1000;

pub fn id(appid: &Value) -> String {
    match appid {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn identity(name: &str, appid: &Value) -> String {
    let app = id(appid);
    if !app.is_empty() {
        return format!("steam:{app}");
    }
    let n = ComposingNormalizer::new_nfkc()
        .normalize(name)
        .to_lowercase();
    let parts = n
        .trim()
        .split(|c: char| c == '_' || c.is_whitespace() || c == '\u{feff}')
        .collect::<Vec<_>>();
    let mut normal = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 && !normal.ends_with(' ') {
            normal.push(' ')
        }
        normal.push_str(part);
    }
    format!("name:{normal}")
}
pub fn matches_identity(record: &Value, source: &str) -> bool {
    if !record.is_object() {
        return false;
    }
    if let Some(s) = record["sourceIdentity"].as_str().filter(|s| !s.is_empty()) {
        return s == source;
    }
    if source.starts_with("steam:") && !record["appid"].is_null() {
        return identity("", &record["appid"]) == source;
    }
    if source.starts_with("name:")
        && let Some(n) = record["name"].as_str().filter(|s| !s.is_empty())
    {
        return identity(n, &Value::Null) == source;
    }
    true
}
pub fn cached<'a>(state: &'a Value, key: &str, source: &str) -> &'a Value {
    let record = &state["art"][key];
    if matches_identity(record, source) {
        record
    } else {
        &Value::Null
    }
}
pub fn on_disk(v: &Value) -> bool {
    v.as_str()
        .filter(|s| s.starts_with("file:"))
        .and_then(|s| Url::parse(s).ok())
        .and_then(|u| u.to_file_path().ok())
        .is_some_and(|p| p.is_file())
}
fn fresh(t: &Value, now: u64, ttl: u64) -> bool {
    t.as_u64()
        .is_some_and(|when| now.saturating_sub(when) < ttl)
}
pub fn reusable(record: &Value, now: u64) -> bool {
    if record["rules"] != RULES {
        return false;
    }
    on_disk(&record["cover"])
        || on_disk(&record["hero"]) && fresh(&record["fetchedAt"], now, REFRESH)
        || !record["cover"].is_string()
            && !record["hero"].is_string()
            && fresh(&record["fetchedAt"], now, RETRY)
}
pub fn reusable_image(record: &Value, kind: &str, now: u64) -> bool {
    if record["rules"] != RULES {
        return false;
    }
    if record[kind].is_string() {
        return on_disk(&record[kind]);
    }
    let tried = if record["attempted"].is_object() {
        &record["attempted"][kind]
    } else {
        &record["fetchedAt"]
    };
    fresh(tried, now, RETRY)
}
pub fn image(record: &Value, kind: &str, appid: &Value) -> Value {
    let special = id(appid) == "292030" || id(appid).is_empty() && id(&record["appid"]) == "292030";
    if (kind == "tile" && special && record["tileSource"].as_str().is_none_or(str::is_empty))
        || !on_disk(&record[kind])
    {
        Value::Null
    } else {
        record[kind].clone()
    }
}
pub fn local(file: &Value, mtime: bool) -> Value {
    let Some(p) = file.as_str().map(Path::new).filter(|p| p.is_file()) else {
        return Value::Null;
    };
    let Ok(mut url) = Url::from_file_path(p) else {
        return Value::Null;
    };
    if mtime
        && let Ok(time) = p.metadata().and_then(|m| m.modified())
        && let Ok(ms) = time.duration_since(SystemTime::UNIX_EPOCH)
    {
        url.set_query(Some(&format!("v={}", ms.as_nanos() as f64 / 1_000_000.0)))
    }
    Value::String(url.into())
}
pub fn card(state: &Value, game: &Value) -> Value {
    let key = key_for(Path::new(game["dir"].as_str().unwrap_or_default()));
    let appid = if game["launcher"] == "Steam" && !game["id"].is_null() {
        &game["id"]
    } else {
        &game["appid"]
    };
    let source = identity(game["name"].as_str().unwrap_or_default(), appid);
    let special = source == "steam:292030";
    let record = cached(state, &key, &source);
    let art = |k: &str| {
        let local = local(&game["artwork"][k], false);
        let stored = image(record, k, appid);
        if (special && !local.is_null()) || stored.is_null() {
            local
        } else {
            stored
        }
    };
    let custom = local(&state["posters"][&key], true);
    let local = local(&game["poster"]["file"], false);
    let cover = image(record, "cover", appid);
    let banner = image(record, "hero", appid);
    let tall = !local.is_null() && game["poster"]["tall"] == true;
    let poster = if !custom.is_null() {
        json!({"url":custom,"tall":true,"custom":true})
    } else if !cover.is_null() && (!special || !tall) {
        json!({"url":cover,"tall":true,"custom":false})
    } else if tall || banner.is_null() && !local.is_null() {
        json!({"url":local,"tall":tall,"custom":false})
    } else if !banner.is_null() {
        json!({"url":banner,"tall":false,"custom":false})
    } else {
        Value::Null
    };
    json!({"poster":poster,"tile":art("tile"),"hero":art("hero")})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn different_store_or_name_cannot_reuse_an_old_cover() {
        assert_eq!(
            identity("  ＦOO___世界  2 ", &Value::Null),
            "name:foo 世界 2"
        );
        assert!(matches_identity(&json!({"appid":77}), "steam:77"));
        assert!(!matches_identity(&json!({"appid":77}), "steam:78"));
        let old = json!({"name":"old","rules":RULES,"fetchedAt":200,"attempted":{"cover":260}});
        assert!(!matches_identity(&old, "name:new"));
        assert!(reusable_image(&old, "cover", RETRY + 200));
        assert!(!reusable_image(&old, "hero", 300));
        assert!(!reusable(&old, RETRY + 200));
    }
}
