//! Pinned versions and byte-level distribution layouts. Match by build ID;
//! an identically numbered localized build can have a different DLL and API.
use super::*;
use crate::components::Library;

macro_rules! manifest {
    ($file:literal) => {
        serde_json::from_str::<Value>(include_str!(concat!("../../../../../../src/core/", $file)))
            .expect("built-in OptiScaler file manifest")
    };
}

pub static PINS: LazyLock<Value> = LazyLock::new(|| manifest!("optiscaler-pins.json"));
pub static CONTROLS: LazyLock<Value> = LazyLock::new(|| manifest!("optiscaler-capabilities.json"));

pub fn build(version: &str) -> Option<&'static Value> {
    rows(&CONTROLS["builds"])
        .iter()
        .find(|b| b["id"] == version)
}

fn append_release(mut archive: Value, meta: &Value, layout: Value) -> Value {
    archive["version"] = meta["id"].clone();
    if meta["label"].is_string() {
        archive["label"] = meta["label"].clone();
    }
    if meta["optionalUpdate"] == true || meta["channel"] == "original" {
        archive["optionalUpdate"] = meta["optionalUpdate"].clone();
    }
    if meta["optionalModel"] == true {
        archive["optionalModel"] = json!(true);
    }
    if meta["capabilities"]["nativeVulkanNr"] == true {
        archive["nativeVulkanNr"] = json!(true);
    }
    if let Some(files) = layout["files"].as_array() {
        let name = if meta["channel"] == "original" {
            "OptiScaler.dll"
        } else {
            "dxgi.dll"
        };
        archive["host"] = files
            .iter()
            .find(|f| f["path"] == name)
            .expect("OptiScaler host")
            .clone();
    }
    archive["layout"] = layout;
    archive
}

pub fn releases() -> &'static [Value] {
    static RELEASES: LazyLock<Vec<Value>> = LazyLock::new(|| {
        let shy = manifest!("optiscaler-shyvortex.json");
        let base = manifest!("optiscaler-0997.json");
        let mut out = Vec::new();
        for meta in rows(&CONTROLS["builds"]) {
            let version = text(&meta["id"]);
            let mut archive = PINS["archives"][version].clone();
            let layout = match text(&meta["channel"]) {
                "forwarded" => PINS["layouts"]["forwarded"].clone(),
                "feeder-presr" => PINS["layouts"]["direct"].clone(),
                "original" => {
                    let release = rows(&shy["releases"])
                        .iter()
                        .find(|r| r["version"] == meta["upstreamVersion"])
                        .expect("original OptiScaler build");
                    let files: Vec<_> = rows(&shy["common"])
                        .iter()
                        .chain(rows(&release["files"]))
                        .collect();
                    let embedded: Vec<_> = files
                        .iter()
                        .filter(|f| text(&f["path"]).starts_with("OptiScaler/streamline/"))
                        .collect();
                    archive = json!({"url":release["url"],"sha256":release["sha256"],"size":release["size"]});
                    json!({"files":files,"streamline":{"embedded":true,"files":embedded}})
                }
                "localized" => {
                    let dist = match version {
                        "0.9.97" => base.clone(),
                        "0.10.0" => manifest!("optiscaler-0100.json"),
                        "0.10.10+rtxfg" => manifest!("optiscaler-01010-rtxfg.json"),
                        "0.10.11+rtxfg" => manifest!("optiscaler-01011-rtxfg.json"),
                        "0.10.16+rtxfg" => manifest!("optiscaler-01016-rtxfg.json"),
                        _ => unreachable!("new localized build requires its file list"),
                    };
                    let streamline = dist.get("streamline").unwrap_or(&base["streamline"]);
                    let files: Vec<_> = rows(&dist["files"])
                        .iter()
                        .chain(rows(&streamline["files"]))
                        .collect();
                    json!({"files":files,"streamline":streamline})
                }
                _ => unreachable!("unknown OptiScaler build family"),
            };
            out.push(append_release(archive, meta, layout));
        }
        out
    });
    &RELEASES
}

pub fn release_for(version: &str) -> &'static Value {
    releases()
        .iter()
        .find(|release| release["version"] == version)
        .unwrap_or(&releases()[0])
}

pub fn library_archive(profile: &Path, release: &Value) -> Option<PathBuf> {
    let library = Library::new(profile, profile);
    let catalog = library.catalog().ok()?;
    for package in rows(&catalog["packages"])
        .iter()
        .filter(|p| p["component"] == "optiscaler")
    {
        if let Some(file) = rows(&package["files"]).iter().find(|f| {
            f["sha256"] == release["sha256"]
                && f["size"] == release["size"]
                && text(&f["rel"]).to_ascii_lowercase().ends_with(".zip")
        }) && library.present(package)
        {
            return child(&library.directory(package).ok()?, text(&file["rel"])).ok();
        }
    }
    None
}

pub fn cached(profile: &Path, release: &Value) -> bool {
    cached_archive(profile, release) || library_archive(profile, release).is_some()
}

pub(super) fn cached_archive(profile: &Path, release: &Value) -> bool {
    let base = format!("components/OptiScaler-{}", text(&release["version"]));
    let archive = child(profile, &format!("{base}.zip"));
    archive.is_ok_and(|path| {
        path.symlink_metadata()
            .is_ok_and(|m| m.is_file() && release["size"] == m.len())
    }) && child(profile, &format!("{base}/.preview-proof.json")).is_ok_and(|path| path.exists())
}
