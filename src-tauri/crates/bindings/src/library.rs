//! Windows game discovery bindings.
use napi::{Env, Error, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use neuralframe_engine::library::{self, aliases, inspection, version::Version};
use std::path::{Path, PathBuf};

fn invalid(err: serde_json::Error) -> Error {
    Error::from_reason(format!("EINVAL: {err}"))
}

/// The requesting browsing worker already owns a background thread. Keep the
/// whole scan there and cross the language boundary once, not once per file.
#[napi]
pub fn discover_games(options: String, sources: Option<String>) -> Result<String> {
    let config = serde_json::from_str(&options).map_err(invalid)?;
    let result = match sources {
        Some(data) => {
            library::discover_from(&config, serde_json::from_str(&data).map_err(invalid)?)
        }
        None => library::discover(&config),
    };
    serde_json::to_string(&result).map_err(invalid)
}

#[napi]
pub fn verified_title(name: String) -> Vec<String> {
    aliases::verified_title(&name).to_vec()
}

#[napi]
pub fn search_aliases(
    launcher: String,
    id: String,
    name: String,
    slug: String,
    manifest_title: bool,
) -> Vec<String> {
    aliases::search(&launcher, &id, &name, &slug, manifest_title).to_vec()
}

#[napi]
pub fn executable_title(game: String, product: String, exe: String) -> Option<String> {
    aliases::executable_title(&game, &product, &exe)
}

#[napi]
pub fn file_version(file: String) -> Option<String> {
    Version::open(Path::new(&file)).number()
}
#[napi]
pub fn product_name(file: String) -> Option<String> {
    Version::open(Path::new(&file)).product()
}
#[napi]
pub fn version_mentions(file: String, text: String) -> bool {
    Version::open(Path::new(&file)).mentions(&text)
}
#[napi]
pub fn matches_nvidia_feature(file: String, feature: String) -> bool {
    Version::open(Path::new(&file)).matches_nvidia(&feature)
}
#[napi]
pub fn matches_upscaler_name(file: String, name: String) -> bool {
    Version::open(Path::new(&file)).matches_upscaler(&name)
}

#[napi]
pub fn bundled_dlss_version(root: String) -> Option<String> {
    inspection::bundled_dlss_version(Path::new(&root))
}

#[napi]
pub fn find_source_addon(root: String) -> Option<String> {
    inspection::find_source_addon(Path::new(&root)).map(|p| p.to_string_lossy().into_owned())
}

#[napi]
pub fn scan_source(root: String) -> Result<String> {
    serde_json::to_string(&inspection::scan_source(Path::new(&root))).map_err(invalid)
}

/// Run all physical I/O on the worker pool. Return a single snapshot so
/// the event loop never waits on an individual PE or host fingerprint.
pub struct ReadScan {
    root: PathBuf,
    preferred: Option<PathBuf>,
    cache: Option<String>,
}

impl Task for ReadScan {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<String> {
        let cache = self
            .cache
            .take()
            .and_then(|s| serde_json::from_str(&s).ok());
        let result = inspection::snapshot(&self.root, self.preferred.as_deref(), cache);
        serde_json::to_string(&result).map_err(invalid)
    }

    fn resolve(&mut self, _: Env, scan: String) -> Result<String> {
        Ok(scan)
    }
}

#[napi]
pub fn scan_inventory(
    root: String,
    preferred: Option<String>,
    cache: Option<String>,
) -> AsyncTask<ReadScan> {
    AsyncTask::new(ReadScan {
        root: root.into(),
        preferred: preferred.map(PathBuf::from),
        cache,
    })
}

#[napi]
pub fn scan_game(root: String, preferred: Option<String>) -> Result<String> {
    let selected = preferred.as_deref().map(Path::new);
    serde_json::to_string(&inspection::scan_game(Path::new(&root), selected)).map_err(invalid)
}

#[napi]
pub fn target_policy(targets: String) -> Result<String> {
    let items: Vec<serde_json::Value> = serde_json::from_str(&targets).map_err(invalid)?;
    let output: Vec<_> = items
        .iter()
        .map(|target| {
            serde_json::json!({
                "routes":library::routes::routes_for(target),
                "components":library::routes::component_routes_for(target),
                "recommendation":library::routes::recommendation(&serde_json::Value::Null,target),
                "monitor":library::routes::supports_monitor(target),
            })
        })
        .collect();
    serde_json::to_string(&output).map_err(invalid)
}

#[napi]
pub fn game_details(
    root: String,
    payload: String,
    state: String,
    preferred: String,
) -> Result<String> {
    let state = serde_json::from_str(&state).map_err(invalid)?;
    let root = Path::new(&root);
    let scan = inspection::scan_game(root, None);
    let view = library::details::Inspection::prepare(root, scan, &state);
    let output = view.details(
        root,
        &state,
        Path::new(&payload),
        &serde_json::json!(preferred),
    );
    serde_json::to_string(&output).map_err(invalid)
}

#[napi]
pub fn compatibility_report(value: String, csv: bool) -> Result<String> {
    let input = serde_json::from_str(&value).map_err(invalid)?;
    let report = library::report::parse(&input).map_err(|e| Error::from_reason(e.to_string()))?;
    if csv {
        Ok(library::report::csv(&report))
    } else {
        serde_json::to_string(&report).map_err(invalid)
    }
}

#[napi]
pub fn assess_games(inputs: String) -> Result<String> {
    let items: Vec<serde_json::Value> = serde_json::from_str(&inputs).map_err(invalid)?;
    let rows = items
        .iter()
        .map(|item| {
            library::report::assess(
                item["name"].as_str().unwrap_or_default(),
                &item["scan"],
                &item["target"],
                &item["hardware"],
                item["antiCheat"] == true,
                !item["installIssue"].is_null(),
            )
            .map_err(|e| Error::from_reason(e.to_string()))
        })
        .collect::<Result<Vec<_>>>()?;
    serde_json::to_string(&rows).map_err(invalid)
}

#[napi]
pub fn resolve_game_version(input: String, engine: bool) -> Result<String> {
    use neuralframe_engine::components::resolution;
    let value = serde_json::from_str(&input).map_err(invalid)?;
    let result = if engine {
        resolution::resolve_engine(&value)
    } else {
        resolution::resolve_replaceable(&value)
    };
    serde_json::to_string(&result).map_err(invalid)
}

#[napi]
pub fn artwork_sources(name: String, appid: String, items: String) -> Result<String> {
    use neuralframe_engine::artwork::{identity, steam};
    let appid = serde_json::from_str(&appid).map_err(invalid)?;
    let rows: Vec<serde_json::Value> = serde_json::from_str(&items).map_err(invalid)?;
    let sources = serde_json::json!({
        "clean":steam::clean_name(&name),"identity":identity(&name,&appid),
        "choice":steam::pick(&rows,&name),"tiles":steam::tile_urls(&name,&appid)
    });
    serde_json::to_string(&sources).map_err(invalid)
}

/// Format only in-memory diagnostics. Gathering files and authorizing saves
/// stay with their owning desktop session.
#[napi]
pub fn diagnostic_text(input: String, now: String) -> Result<String> {
    use neuralframe_engine::maintenance::diagnostics;
    use serde_json::{Value, json};
    let input: Value = serde_json::from_str(&input).map_err(invalid)?;
    let summary =
        diagnostics::summary(&input, &now).map_err(|e| Error::from_reason(e.to_string()))?;
    let mut facts = diagnostics::environment_facts(&input["snapshot"], &input["failure"])
        .map_err(|e| Error::from_reason(e.to_string()))?;
    facts["activity"] = input["activity"].clone();
    let blank = Path::new("");
    let (report, _) = diagnostics::report(blank, None, blank, &facts, &now, None)
        .map_err(|e| Error::from_reason(e.to_string()))?;
    serde_json::to_string(&json!({"summary":summary,"facts":facts,"report":report}))
        .map_err(invalid)
}

#[napi]
pub fn addon_catalog(
    state: String,
    payload: String,
    folder: String,
    base: String,
) -> Result<String> {
    use neuralframe_engine::maintenance::addons;
    let state = serde_json::from_str(&state).map_err(invalid)?;
    let base = Path::new(&base);
    serde_json::to_string(&serde_json::json!({
        "rows":addons::library(&state,Path::new(&payload),&[folder.into()]),
        "replacement":addons::replacement(&state,base),
        "companions":addons::companions(&state,base)
    }))
    .map_err(invalid)
}

#[napi]
pub fn overlay_file(file: String) -> Result<String> {
    let binary = neuralframe_engine::maintenance::overlay::read_native(Path::new(&file))
        .map_err(|e| Error::from_reason(e.to_string()))?;
    serde_json::to_string(
        &serde_json::json!({"architecture":binary.architecture,"sha256":binary.sha256}),
    )
    .map_err(invalid)
}

/// Parse an offline release snapshot with no network or cache operations.
#[napi]
pub fn published_component_index(input: String, now: f64, strict: bool) -> Result<String> {
    use neuralframe_engine::components::updates::published;
    use serde_json::{Value, json};
    let input: Value = serde_json::from_str(&input).map_err(invalid)?;
    let result = match input["schema"].as_u64() {
        Some(2) => published::validate_v2(&input, now as i64),
        _ if strict => published::validate_v3(&input, now as i64),
        _ => published::parse_v3(&input, now as i64),
    };
    let output = match result {
        Ok(value) => json!({"ok":true,"value":value}),
        Err(e) => json!({"ok":false,"expired":published::expired(&e)}),
    };
    serde_json::to_string(&output).map_err(invalid)
}

#[napi]
pub fn release_observations(input: String) -> Result<String> {
    use neuralframe_engine::components::updates::observations;
    use serde_json::{Value, json};
    let input: Value = serde_json::from_str(&input).map_err(invalid)?;
    let mut old = input["old"].clone();
    observations::active_metadata(&mut old);
    let mut index = json!({});
    let when = input["checkedAt"].as_str().unwrap_or_default();
    let result = observations::record_additions(&old, &mut index, &input["observations"], when);
    let mut tracked = old["trackedReleases"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let incoming = input["incoming"].as_array().map_or(&[][..], Vec::as_slice);
    let previous = old["candidates"].as_array().map_or(&[][..], Vec::as_slice);
    let packages = input["packages"].as_array().map_or(&[][..], Vec::as_slice);
    observations::track_local_releases(&mut tracked, incoming, packages);
    let keys = input["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let partial = observations::partial_candidates(
        incoming,
        previous,
        &old["additionHistory"],
        &keys,
        input["stale"] != false,
    );
    serde_json::to_string(
        &json!({"old":old,"index":index,"result":result,"tracked":tracked,"partial":partial}),
    )
    .map_err(invalid)
}
