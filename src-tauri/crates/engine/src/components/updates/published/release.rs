//! Validation shared between snapshots and provider responses.
use super::super::discovery;
use super::*;
use discovery::encoded;

pub fn asset_url(repo: &str, tag: &str, name: &str) -> String {
    format!(
        "https://github.com/{repo}/releases/download/{}/{}",
        encoded(tag),
        encoded(name)
    )
}
pub fn model_path(tag: &str) -> String {
    let repo = text(&providers()["smartergamers-nr"]["repo"]);
    format!("{repo}/refs/tags/{tag}/resources/payload/streamline/nvngx_dlssnr.dll")
}
fn keys(repo: &str, schema: u8) -> Option<&'static [&'static str]> {
    repositories(schema)
        .iter()
        .find(|r| r.0 == repo)
        .map(|r| r.1.as_slice())
}
pub fn endpoint(repo: &str, schema: u8) -> Option<String> {
    let provider = &providers()[*keys(repo, schema)?.first()?];
    let tail = if let Some(tag) = provider["releaseTag"].as_str() {
        format!("/releases/tags/{}", encoded(tag))
    } else if provider["versionTag"].is_object() {
        "/tags?per_page=100".into()
    } else {
        "/releases?per_page=100".into()
    };
    Some(format!("https://api.github.com/repos/{repo}{tail}"))
}
fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.encode_utf16().count() <= 256
        && !tag.chars().any(|c| c.is_ascii_control() || c == '\\')
        && tag.split('/').all(|part| !matches!(part, "" | "." | ".."))
}
fn valid_file(name: &str) -> bool {
    !name.is_empty()
        && name.encode_utf16().count() <= 255
        && !name
            .chars()
            .any(|c| c.is_ascii_control() || matches!(c, '\\' | '/'))
}
fn safe_int(v: &Value, positive: bool) -> bool {
    v.as_u64()
        .is_some_and(|n| n <= 9_007_199_254_740_991 && (!positive || n > 0))
}
fn matches_keys(keys: &[&str], name: &str) -> bool {
    keys.iter().any(|key| discovery::matches(key, name))
}
pub fn matches(repo: &str, name: &str, schema: u8) -> bool {
    keys(repo, schema).is_some_and(|keys| matches_keys(keys, name))
}
fn digest(asset: &Value) -> bool {
    let Some(field) = asset.get("digest") else {
        return false;
    };
    let digest = text(field).as_bytes();
    field.is_null()
        || digest.len() == 71
            && digest[..7].eq_ignore_ascii_case(b"sha256:")
            && digest[7..].iter().all(u8::is_ascii_hexdigit)
}
fn asset_info(asset: &Value) -> Value {
    json!({"id":asset["id"],"name":asset["name"],"size":asset["size"],"digest":asset["digest"],"created_at":asset["created_at"]})
}
fn record(row: &Value, assets: Vec<Value>, has_assets: bool) -> Value {
    json!({"id":row["id"],"tag_name":row["tag_name"],"prerelease":row["prerelease"],
        "published_at":row["published_at"],"hasAssets":has_assets,"assets":assets})
}

/// Strip repository-provided URLs after checking their origin, tag and name.
pub fn compact_release(repo: &str, row: &Value, schema: u8) -> Result<Value> {
    let invalid = if schema == 2 { V2 } else { V3 };
    let keys = keys(repo, schema).ok_or_else(|| anyhow!("Unknown active repository: {repo}"))?;
    let provider = &providers()[keys[0]];
    if provider["versionTag"].is_object() {
        return Ok(json!({"name":row["name"]}));
    }
    ensure!(row["draft"] != true && row["assets"].is_array(), invalid);
    let tag = text(&row["tag_name"]);
    let mut selected = vec![];
    for item in rows(&row["assets"]) {
        let name = text(&item["name"]);
        ensure!(valid_file(name), invalid);
        if !matches_keys(keys, name) {
            continue;
        }
        ensure!(
            crate::download::allowed_asset(
                text(&item["browser_download_url"]),
                repo,
                Some(tag),
                Some(name)
            ),
            invalid
        );
        selected.push(asset_info(item));
    }
    Ok(record(row, selected, !rows(&row["assets"]).is_empty()))
}
pub(super) fn validate(
    repo: &str,
    keys: &[&str],
    input: &Value,
    schema: u8,
    reconstruct: bool,
) -> Result<Value> {
    let invalid = if schema == 2 { V2 } else { V3 };
    let provider = &providers()[keys[0]];
    let rows_in = rows(input);
    ensure!((1..=10_000).contains(&rows_in.len()), invalid);
    if let Some(tag) = provider["releaseTag"].as_str() {
        ensure!(rows_in.len() == 1 && rows_in[0]["tag_name"] == tag, invalid);
    }
    let tags = provider["versionTag"].is_object();
    let mut seen = HashSet::new();
    let mut output = Vec::with_capacity(rows_in.len());
    for row in rows_in {
        let tag = text(&row[if tags { "name" } else { "tag_name" }]);
        ensure!(valid_tag(tag) && seen.insert(tag), invalid);
        if tags {
            output.push(json!({"name":tag}));
            continue;
        }
        ensure!(
            safe_int(&row["id"], true)
                && row["prerelease"].is_boolean()
                && row["hasAssets"].is_boolean()
                && row["assets"].is_array()
                && (row["hasAssets"] == true || rows(&row["assets"]).is_empty()),
            invalid
        );
        timestamp(&row["published_at"], invalid)?;
        let mut names = HashSet::new();
        let mut assets = vec![];
        for item in rows(&row["assets"]) {
            let name = text(&item["name"]);
            ensure!(
                safe_int(&item["id"], true)
                    && valid_file(name)
                    && matches_keys(keys, name)
                    && names.insert(name)
                    && safe_int(&item["size"], schema == 3)
                    && digest(item),
                invalid
            );
            timestamp(&item["created_at"], invalid)?;
            let mut parsed = asset_info(item);
            if reconstruct {
                parsed["browser_download_url"] = json!(asset_url(repo, tag, name));
            }
            assets.push(parsed);
        }
        output.push(record(row, assets, row["hasAssets"] == true));
    }
    Ok(Value::Array(output))
}
