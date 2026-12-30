//! Normalize public feed and GitHub API releases into the same catalog.
//! The provider contract fixes the repository, tag and accepted file names.
use super::*;
use crate::download::allowed_asset;
use regex::Regex;
use std::collections::HashMap;

pub fn component_for(key: &str) -> Option<&'static str> {
    entries(definitions())
        .find(|(_, d)| d["online"] == key || rows(&d["additionalOnline"]).iter().any(|p| p == key))
        .map(|(id, _)| id.as_str())
}
pub fn valid_tag(tag: &str) -> bool {
    tag.split('/').all(|p| {
        !matches!(p, "" | "." | "..")
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
}
pub fn stable(tag: &str) -> bool {
    static DEVELOPMENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:^|[-_.])(alpha|beta|rc|pre)(?:[-_.0-9]|$)").unwrap());
    !DEVELOPMENT.is_match(tag)
}

pub fn encoded(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char)
        } else {
            use std::fmt::Write;
            write!(out, "%{b:02X}").unwrap()
        }
    }
    out
}
fn pattern(provider: &str, field: &str) -> Option<&'static Regex> {
    static PATTERNS: LazyLock<HashMap<&str, HashMap<&str, Regex>>> = LazyLock::new(|| {
        entries(providers())
            .map(|(name, p)| {
                let compiled = ["asset", "versionTag", "recordTag"]
                    .into_iter()
                    .filter_map(|key| {
                        let expr = p[key]["pattern"].as_str()?;
                        // JS \w and \d use ASCII characters. Keep Unicode for wildcard
                        // matching, notably the universal and original OptiScaler ZIPs.
                        let expr = expr
                            .replace(r"\w", "A-Za-z_0-9")
                            .replace(r"[a-f\d]", "[a-f0-9]")
                            .replace(r"\d", "[0-9]");
                        let re = regex::RegexBuilder::new(&expr)
                            .case_insensitive(text(&p[key]["flags"]).contains('i'))
                            .build()
                            .expect("built-in release expression");
                        Some((key, re))
                    })
                    .collect();
                (name.as_str(), compiled)
            })
            .collect()
    });
    PATTERNS.get(provider)?.get(field)
}
pub fn matches(provider: &str, name: &str) -> bool {
    !name.contains(['\u{2028}', '\u{2029}', '\r', '\n'])
        && pattern(provider, "asset").is_some_and(|p| p.is_match(name))
}

fn signature(v: Value) -> String {
    hash(serde_json::to_vec(&v).unwrap())
}
pub fn candidates(releases: &[Value], provider: &str) -> Vec<Value> {
    let Some(component) = component_for(provider) else {
        return vec![];
    };
    let def = &providers()[provider];
    let repo = text(&def["repo"]);
    let fixed = def["releaseTag"].as_str();
    let mut out = vec![];
    for release in releases {
        if let Some(pattern) = pattern(provider, "versionTag") {
            let tag = text(&release["name"]);
            if let Some(version) = pattern.captures(tag).and_then(|c| c.get(1)) {
                let url = format!("https://github.com/{repo}/releases/tag/{tag}");
                out.push(json!({"id":signature(json!([provider,tag])),"component":component,"provider":provider,"repo":repo,"tag":tag,
                    "version":version.as_str(),"name":"","url":url,"releaseUrl":url,"releaseOnly":true,"size":0,"sha256":null,"downloadable":false}));
            }
            continue;
        }
        let tag = text(&release["tag_name"]);
        let prerelease = release["prerelease"] == true;
        if release["draft"] == true
            || tag.is_empty()
            || match fixed {
                Some(f) => f != tag,
                None => def["includePrerelease"] != true && (prerelease || !stable(tag)),
            }
        {
            continue;
        }
        let release_url = format!("https://github.com/{repo}/releases/tag/{}", encoded(tag));
        if pattern(provider, "recordTag").is_some_and(|r| r.is_match(tag))
            && release["hasAssets"] != true
            && release["assets"].as_array().is_some_and(Vec::is_empty)
        {
            let mut entry = json!({"id":signature(json!([provider,tag])),"component":component,"provider":provider,"repo":repo,"tag":tag,
                "name":"","url":release_url,"releaseUrl":release_url,"releaseOnly":true,"prerelease":prerelease,"size":0,"sha256":null,"downloadable":false});
            if let Some(date) = release["published_at"].as_str() {
                entry["publishedAt"] = json!(date)
            }
            out.push(entry);
        }
        for asset in rows(&release["assets"]) {
            let name = text(&asset["name"]);
            let url = text(&asset["browser_download_url"]);
            if name.contains(['\u{2028}', '\u{2029}', '\r', '\n']) {
                continue;
            }
            let Some(m) = pattern(provider, "asset").and_then(|re| re.captures(name)) else {
                continue;
            };
            if !allowed_asset(url, repo, Some(tag), Some(name)) {
                continue;
            }
            let v = m.get(1).map_or("", |s| s.as_str());
            let version = if def["versionedTag"] == true {
                if tag != format!("v{v}") {
                    continue;
                }
                Some(if provider == "feeder-presr" {
                    format!("{v}-presr")
                } else {
                    v.into()
                })
            } else if provider == "sm86" && v.to_ascii_lowercase().contains("-bugfix") {
                if tag != v {
                    continue;
                }
                Some(v.into())
            } else if fixed.is_some() {
                let mut value = v.to_string();
                if let Some(part) = m.get(2) {
                    value.push_str(&format!("+rtxfg.{}", part.as_str()))
                }
                if let Some(part) = m.get(3) {
                    value.push_str(&format!(".hf{}", part.as_str()))
                }
                Some(value)
            } else if matches!(provider, "rhi-rr" | "rhi-streamline") {
                let prefix = if provider == "rhi-rr" {
                    "dlssd-"
                } else {
                    "streamline-"
                };
                if tag != format!("{prefix}{v}") {
                    continue;
                }
                Some(v.into())
            } else if matches!(component, "anr" | "anr-addon") {
                Some(
                    if tag
                        .get(..5)
                        .is_some_and(|s| s.eq_ignore_ascii_case("FG-V."))
                    {
                        tag[5..].to_owned()
                    } else {
                        tag.to_owned()
                    },
                )
            } else {
                None
            };
            let digest = text(&asset["digest"]).to_ascii_lowercase();
            let sha = digest.strip_prefix("sha256:").filter(|s| digest_id(s));
            let downloadable = sha.is_some() && patches::valid_size(&asset["size"]);
            let id = signature(json!([
                provider,
                release["id"],
                asset["id"],
                asset["digest"]
            ]));
            let mut entry = json!({"id":id,"component":component,"provider":provider,"repo":repo,"tag":tag,"name":name,"url":url,
                "releaseUrl":release_url,"prerelease":prerelease,"sha256":sha,"downloadable":downloadable});
            if let Some(size) = asset.get("size") {
                entry["size"] = size.clone()
            }
            if let Some(v) = version {
                entry["version"] = json!(v)
            }
            let date = if fixed.is_some() {
                &asset["created_at"]
            } else {
                &release["published_at"]
            };
            if date.is_string() {
                entry["publishedAt"] = date.clone()
            }
            out.push(entry)
        }
    }
    if fixed.is_some() {
        out.sort_by(|a, b| text(&b["publishedAt"]).cmp(text(&a["publishedAt"])))
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contracts_and_tag_paths() {
        for (key, def) in entries(providers()) {
            assert_eq!(component_for(key).is_some(), active(key), "{key}");
            assert_eq!(def["asset"].is_object(), pattern(key, "asset").is_some());
        }
        assert!(valid_tag("v1.1/20-alpha"));
        assert!(!valid_tag("v1/../bad"));
        assert!(!stable("v3.1-rc2"));
        assert!(stable("v3.1-preview"));
        assert_eq!(encoded("v1/a +"), "v1%2Fa%20%2B");
    }
}
