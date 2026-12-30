use super::*;
use regex::Regex;
use std::cmp::Ordering;

fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let i = a.iter().take_while(|b| b.is_ascii_digit()).count();
            let j = b.iter().take_while(|b| b.is_ascii_digit()).count();
            let l = a[..i].iter().position(|c| *c != b'0').unwrap_or(i);
            let r = b[..j].iter().position(|c| *c != b'0').unwrap_or(j);
            let cmp = (i - l).cmp(&(j - r)).then_with(|| a[l..i].cmp(&b[r..j]));
            if cmp != Ordering::Equal {
                return cmp;
            }
            a = &a[i..];
            b = &b[j..];
        } else {
            let cmp = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
            if cmp != Ordering::Equal {
                return cmp;
            }
            a = &a[1..];
            b = &b[1..];
        }
    }
    a.len().cmp(&b.len())
}
pub fn version_parts(raw: &str, prerelease: bool) -> Value {
    static DOTTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+(?:\.[0-9]+)+").unwrap());
    static BUILD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:(?:fg-v\.)?b|v)?([0-9]+)(?:$|[-_. ]|rc|beta|alpha|preview|pre)").unwrap()
    });
    static DELTA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\+rtxfg\.([0-9]+)(?:\.hf([0-9]+))?").unwrap());
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]+(?:\.[0-9]+)*").unwrap());
    let raw = raw.trim().to_ascii_lowercase();
    let hit = DOTTED.find(&raw).or_else(|| BUILD.captures(&raw)?.get(1));
    let suffix = &raw[hit.map_or(0, |h| h.end())..];
    let mut version = hit.map_or("", |h| h.as_str());
    while let Some(s) = version.strip_suffix(".0") {
        version = s
    }
    let mut stage = if prerelease { -1 } else { 0 };
    let mut revision = "0";
    let mut hotfix = "0";
    if let Some(cap) = DELTA.captures(suffix) {
        stage = 1;
        revision = cap.get(1).unwrap().as_str();
        hotfix = cap.get(2).map_or("0", |v| v.as_str());
    } else {
        let suffix = suffix.trim_start_matches(['-', '_', '.', ' ']);
        let i = suffix
            .bytes()
            .take_while(|b| b.is_ascii_alphabetic())
            .count();
        let label = &suffix[..i];
        let named = match label {
            "rc" => Some(-1),
            "beta" | "b" | "preview" | "pre" => Some(-2),
            "alpha" | "a" => Some(-3),
            "dev" | "nightly" | "snapshot" | "canary" | "experimental" => Some(-4),
            "bugfix" | "hotfix" | "patch" | "fix" | "hf" | "v" => Some(1),
            _ => None,
        };
        if let Some(s) = named {
            stage = s;
            revision = NUMBER
                .find(suffix[i..].trim_start_matches(['-', '_', '.', ' ']))
                .map_or("0", |m| m.as_str())
        }
    }
    json!({"version":version,"stage":stage,"revision":revision,"hotfix":hotfix})
}
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let left = version_parts(a, false);
    let right = version_parts(b, false);
    if left["version"] == "" && right["version"] == "" {
        return natural(a, b);
    }
    natural(text(&left["version"]), text(&right["version"]))
        .then_with(|| left["stage"].as_i64().cmp(&right["stage"].as_i64()))
        .then_with(|| natural(text(&left["revision"]), text(&right["revision"])))
        .then_with(|| natural(text(&left["hotfix"]), text(&right["hotfix"])))
}
pub fn withdrawn(index: &Value) -> Vec<Value> {
    let mut ids = Vec::new();
    for r in rows(&index["trackedReleases"]) {
        if r["withdrawn"] == true && r["packageId"].is_string() && !ids.contains(&r["packageId"]) {
            ids.push(r["packageId"].clone())
        }
    }
    for r in rows(&index["trackedReleases"]) {
        if r["withdrawn"] != true {
            ids.retain(|id| *id != r["packageId"])
        }
    }
    ids
}
impl Library {
    pub fn optiscaler_status(&self) -> Value {
        let index = updates::read_index(self).unwrap_or_default();
        let candidates = rows(&index["candidates"])
            .iter()
            .filter(|c| {
                c["component"] == "optiscaler" && providers().get(text(&c["provider"])).is_some()
            })
            .collect::<Vec<_>>();
        json!({"candidates":candidates,"withdrawn":withdrawn(&index)})
    }
}
