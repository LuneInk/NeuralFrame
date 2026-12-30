//! Build a single version picker from cached packages, pinned runtime packs
//! and downloadable releases. Preserve the exact identity of each source.
use super::{
    Value, accepted, candidates, compare_versions, files::Targets, json, or, rows, text, truthy,
};
use std::collections::HashSet;

pub fn engine_matches_constraints(engine: &Value, input: &Value) -> bool {
    truthy(&engine["compatible"])
        && truthy(&engine["verified"])
        && [
            ("xeMfg", "xeMfgStreamline"),
            ("sceneFeed", "sceneFeed"),
            ("requireStreamline", "sceneFeedStreamline"),
        ]
        .into_iter()
        .all(|(request, capability)| {
            !truthy(&input[request]) || truthy(&engine["capabilities"][capability])
        })
}

fn engine_component(name: &str) -> bool {
    matches!(name, "encore" | "mfg-universal")
}

pub fn downloadable(c: &Value) -> bool {
    let digest = text(&c["sha256"]);
    if !accepted(c)
        || c["downloadable"] != true
        || digest.len() != 64
        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        || truthy(&c["prerelease"])
    {
        return false;
    }
    let component = text(&c["component"]);
    if component == "dlss-nr"
        && !matches!(
            text(&c["modelRequirements"]["source"]),
            "fingerprint" | "binary"
        )
    {
        return false;
    }
    if engine_component(component) {
        truthy(&c["compatibility"]["gameSelectable"])
            && engine_matches_constraints(&c["engine"], &Value::Null)
    } else {
        c["compatibility"]["ready"] == true
    }
}

fn matches_model(entry: &Value, input: &Value) -> bool {
    let architectures = rows(&entry["modelRequirements"]["architectures"]);
    entry["component"] != "dlss-nr"
        || input["nvidiaPresent"] != false
            && (architectures.is_empty()
                || !truthy(&input["gpuSm"])
                || architectures.contains(&input["gpuSm"]))
}

fn infer_bits(candidate: &Value, name: &str) -> &'static [u8] {
    let lower = format!("{}.{name}", text(&candidate["name"])).to_lowercase();
    let token = |tokens: &[&str]| {
        lower
            .split(['.', '_', '-'])
            .any(|part| tokens.contains(&part))
    };
    if lower.ends_with(".addon32") || token(&["x86", "win32", "32bit"]) {
        &[32]
    } else if lower.ends_with(".addon64")
        || lower.contains("nvngx_dlss")
        || token(&["x64", "win64", "64bit"])
    {
        &[64]
    } else {
        &[64, 32]
    }
}

fn keys(entry: &Value, definition: &Value, pack: &Value) -> Vec<String> {
    let paired = rows(&pack["files"]);
    let mut keys = Vec::new();
    if paired.is_empty() {
        for rel in rows(&definition["files"]) {
            let name = text(rel).to_lowercase();
            for bits in infer_bits(entry, &name) {
                keys.push(format!("{name}/{bits}"))
            }
        }
    } else {
        for file in paired {
            let name = text(&file["path"])
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or_default()
                .to_lowercase();
            if let Some(bits @ (32 | 64)) = file["bitness"].as_u64() {
                keys.push(format!("{name}/{bits}"));
            } else {
                for bits in infer_bits(entry, &name) {
                    keys.push(format!("{name}/{bits}"))
                }
            }
        }
    }
    keys
}

fn release_flags(option: &mut Value, pkg: &Value, library: &Value) {
    let releases = candidates(library)
        .iter()
        .filter(|v| v["component"] == pkg["component"] && v["cachedPackageId"] == pkg["id"])
        .collect::<Vec<_>>();
    for key in ["prerelease", "stale"] {
        option[key] = json!(
            truthy(&pkg[key]) || !releases.is_empty() && releases.iter().all(|r| truthy(&r[key]))
        );
    }
}

fn size(raw: &Value) -> Value {
    if raw.is_number() {
        return raw.clone();
    }
    let n = text(raw).trim();
    if let Ok(value) = n.parse::<i64>() {
        return json!(value);
    }
    if let Ok(value) = n.parse::<f64>()
        && value.is_finite()
    {
        return json!(value);
    }
    json!(0)
}

fn sort(options: &mut [Value]) {
    options.sort_by(|a, b| {
        let flag = |v: &Value, name: &str| truthy(&v[name]);
        compare_versions(text(&b["version"]), text(&a["version"]))
            .then_with(|| flag(a, "prerelease").cmp(&flag(b, "prerelease")))
            .then_with(|| flag(b, "cached").cmp(&flag(a, "cached")))
            .then_with(|| flag(b, "recommended").cmp(&flag(a, "recommended")))
            .then_with(|| flag(b, "trustedAdapter").cmp(&flag(a, "trustedAdapter")))
            .then_with(|| {
                crate::library::compare_names(
                    text(&a["optionValue"]),
                    text(&b["optionValue"]),
                    false,
                )
            })
    });
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Package,
    Pack,
    Candidate,
}

fn collect(input: &Value, engine: bool) -> Vec<Value> {
    let component = text(&input["component"]);
    let library = &input["library"];
    if library.is_null() || component.is_empty() || engine && !engine_component(component) {
        return Vec::new();
    }
    let targets = Targets::collect(input);
    let definition = &library["definitions"][component];
    let title = definition["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(component);
    let packs = rows(&library["runtimePacks"])
        .iter()
        .filter(|p| p["component"] == component)
        .collect::<Vec<_>>();
    let pack_ids = packs
        .iter()
        .flat_map(|p| rows(&p["packageIds"]))
        .filter_map(Value::as_str)
        .collect::<HashSet<_>>();
    let withdrawn = rows(&library["updates"]["withdrawn"])
        .iter()
        .filter(|v| v["component"] == component)
        .filter_map(|v| v["packageId"].as_str())
        .collect::<HashSet<_>>();
    let mut seen_packages = HashSet::new();
    let mut seen_packs = HashSet::new();
    let mut seen_sha = HashSet::new();
    let records = rows(&library["packages"])
        .iter()
        .map(|p| (Kind::Package, p))
        .chain(packs.iter().map(|p| (Kind::Pack, *p)))
        .chain(candidates(library).iter().map(|c| (Kind::Candidate, c)));
    let mut options = Vec::new();
    for (kind, entry) in records {
        if entry["component"] != component || !accepted(entry) {
            continue;
        }
        let state = &entry["compatibility"];
        let id = text(&entry["id"]);
        let paired = text(&entry["pairedPackId"]);
        let digest = text(&entry["sha256"]).to_ascii_lowercase();
        match kind {
            Kind::Package if !truthy(&entry["present"]) => continue,
            Kind::Pack
                if truthy(&entry["downloaded"])
                    || rows(&entry["packageIds"])
                        .iter()
                        .any(|id| seen_packages.contains(text(id))) =>
            {
                continue;
            }
            Kind::Candidate => {
                if truthy(&entry["cachedPackageId"])
                    || !downloadable(entry)
                    || !paired.is_empty() && seen_packs.contains(paired)
                    || seen_sha.contains(&digest)
                {
                    continue;
                }
                if component == "dlss-nr"
                    && (!truthy(&input["gpuSm"])
                        || !rows(&entry["modelRequirements"]["architectures"])
                            .contains(&input["gpuSm"]))
                {
                    continue;
                }
            }
            _ => (),
        }
        let mut option = json!({"component":component});
        let mut version = &entry["version"];
        if kind == Kind::Candidate {
            version = or(version, &entry["tag"])
        }
        if engine {
            if !engine_matches_constraints(&entry["engine"], input) {
                continue;
            }
            version = or(&entry["engine"]["version"], version);
            option["engine"] = entry["engine"].clone();
            option["recommended"] = json!(truthy(&entry["engine"]["recommended"]));
        } else {
            if !truthy(&state["ready"]) || !matches_model(entry, input) {
                continue;
            }
            let native_only = truthy(&state["nativeOnly"]);
            let keys = match kind {
                Kind::Package => rows(&entry["files"])
                    .iter()
                    .map(|f| format!("{}/{}", text(&f["rel"]).to_lowercase(), f["bitness"]))
                    .collect::<Vec<_>>(),
                Kind::Pack => keys(entry, definition, entry),
                Kind::Candidate => {
                    let pack = packs
                        .iter()
                        .copied()
                        .find(|p| !paired.is_empty() && p["id"] == paired)
                        .unwrap_or(&Value::Null);
                    keys(entry, definition, pack)
                }
            };
            if !targets.allows(&keys, native_only) {
                continue;
            }
            option["targetKeys"] = json!(keys);
            option["nativeOnly"] = json!(native_only);
            option["recommended"] = json!(
                kind == Kind::Pack
                    || kind == Kind::Package
                        && (entry["trustedAdapter"] == true || pack_ids.contains(id))
            );
        }
        option["version"] = version.clone();
        option["cached"] = json!(kind == Kind::Package);
        option["trustedAdapter"] =
            json!(kind == Kind::Pack || kind == Kind::Package && truthy(&entry["trustedAdapter"]));
        option["withdrawn"] = json!(kind == Kind::Package && withdrawn.contains(id));
        if kind == Kind::Package {
            seen_packages.insert(id);
            if engine {
                if let Some(hash) = entry["archiveSha256"].as_str().filter(|s| !s.is_empty()) {
                    seen_sha.insert(hash.to_ascii_lowercase());
                }
            } else {
                for f in rows(&entry["files"]) {
                    if let Some(sha) = f["sha256"].as_str().filter(|s| !s.is_empty()) {
                        seen_sha.insert(sha.to_ascii_lowercase());
                    }
                }
                option["files"] = json!(rows(&entry["files"]));
                option["releaseVersions"] = json!(rows(&state["releaseVersions"]));
            }
            option["kind"] = json!("package");
            option["source"] = json!(text(&entry["source"]));
            option["optionValue"] = json!(id);
            option["packageId"] = json!(id);
            release_flags(&mut option, entry, library);
            option["pkg"] = entry.clone();
        } else {
            let default_name = format!("{title} {}", text(version));
            option["size"] = size(&entry["size"]);
            option["sha256"] = or(&entry["sha256"], &Value::Null).clone();
            option["prerelease"] = json!(truthy(&entry["prerelease"]));
            if kind == Kind::Pack {
                seen_packs.insert(id);
                if !digest.is_empty() {
                    seen_sha.insert(digest);
                }
                option["kind"] = json!("pack");
                option["optionValue"] = json!(format!("pack:{id}"));
                option["packId"] = json!(id);
                option["source"] = json!(
                    entry["repository"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("内置推荐")
                );
                option["dependency"] = json!(format!("runtime:{id}"));
                option["downloadName"] = json!(
                    entry["name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&default_name)
                );
                option["pack"] = entry.clone();
            } else {
                option["kind"] = json!("candidate");
                option["optionValue"] = json!(format!("candidate:{id}"));
                option["candidateId"] = json!(id);
                option["source"] = json!(text(&entry["repo"]));
                option["dependency"] = json!(format!("library:{id}"));
                option["downloadName"] = json!(default_name);
                option["candidate"] = entry.clone();
            }
        }
        options.push(option)
    }
    sort(&mut options);
    options
}

pub fn collect_replaceable_options(input: &Value) -> Vec<Value> {
    collect(input, false)
}
pub fn collect_engine_options(input: &Value) -> Vec<Value> {
    collect(input, true)
}
