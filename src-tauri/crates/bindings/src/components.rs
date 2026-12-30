//! Run the same component methods used by the desktop in parity fixtures.
use napi::{Env, Error, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use neuralframe_engine::components::{self, Library};
use neuralframe_engine::{download::Transfer, review, runtime};
use serde_json::{Value, json};
use std::{path::Path, sync::atomic::AtomicBool};

mod releases;
pub struct LibraryTask(String, String, String);
impl Task for LibraryTask {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        let input: Value =
            serde_json::from_str(&self.2).map_err(|e| Error::from_reason(e.to_string()))?;
        let text = |field: &str| input[field].as_str().unwrap_or_default();
        let lib = Library::new(Path::new(&self.0), Path::new(text("resources")));
        let dir = Path::new(text("dir"));
        let result = match self.1.as_str() {
            "initialize" | "builtins" => {
                let mut lib = lib;
                if let Some(path) = input["payload"].as_str() {
                    lib.payload = path.into();
                }
                if let Some(path) = input["bundled"].as_str() {
                    lib.bundled = path.into();
                }
                if self.1 == "initialize" {
                    lib.initialize().map(|v| serde_json::json!(v))
                } else {
                    lib.builtins().map(Value::Array)
                }
            }
            "runtimeList" | "runtimeRequire" | "runtimePrepare" => {
                let mut lib = lib;
                if let Some(p) = input["bundled"].as_str() {
                    lib.bundled = p.into();
                }
                let cache = runtime::Cache::new(&lib);
                let ids = input["ids"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect::<Vec<_>>();
                match self.1.as_str() {
                    "runtimeList" => cache
                        .list(
                            input["packages"]
                                .as_array()
                                .map(Vec::as_slice)
                                .unwrap_or_default(),
                        )
                        .map(Value::Array),
                    "runtimeRequire" => Ok(match cache.require_ids(&ids, &input["model"]) {
                        Ok(()) => json!({"ok":true}),
                        Err(e) => review::response(&e),
                    }),
                    _ => {
                        let mut progress = vec![];
                        cache
                            .prepare(&ids, &Transfer::default(), &Value::Null, |v| {
                                progress.push(v)
                            })
                            .map(|()| json!(progress))
                    }
                }
            }
            "prepareAddon" => {
                let mut lib = lib;
                if let Some(path) = input["bundled"].as_str() {
                    lib.bundled = path.into();
                }
                let tx = Transfer::default();
                if input["cancel"] == true {
                    tx.cancel(false);
                }
                // Fixture calls use an invalid mirror to prevent a missing package
                // from turning an offline test into an unplanned download.
                runtime::prepare_addon(&lib, text("id"), &tx, &json!("file://offline"), |_| {})
                    .map(|base| json!(base))
            }
            "releaseCandidates" => Ok(json!(components::updates::discovery::candidates(
                input["releases"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
                text("provider")
            ))),
            "downloadRelease" => releases::download(&lib, &input),
            "refreshCheck" => releases::check(&lib, &input),
            "updatesStatus" => {
                let packages = input["packages"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                components::updates::read_index(&lib).map(|idx| {
                    components::updates::annotate(
                        &lib,
                        &idx,
                        packages,
                        &components::patches::Index::read(&lib.profile),
                        input["engines"] == true,
                        false,
                    )
                })
            }
            "compareVersions" => Ok(json!(
                components::compare_versions(text("a"), text("b")) as i8
            )),
            "recommendedSelection" => Ok(review::batch::recommended(
                &input["profile"],
                input["packages"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
                input["rows"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            )),
            "reviewInventory" => review::Review::new(&lib.profile).inventory(dir),
            "reviewLock" => {
                review::Review::new(&lib.profile).set_lock(dir, input["enabled"] == true)
            }
            "managedSelection" => {
                review::managed::resolve_selection(&lib, dir, &input["selected"], &input["request"])
            }
            "cacheOperation" | "cacheVersions" => {
                use components::cache;
                let ctx = cache::Context {
                    games: vec![],
                    tracked: input["tracked"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(Into::into)
                        .collect(),
                    opti_versions: input["opti"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(Into::into)
                        .collect(),
                };
                if self.1 == "cacheVersions" {
                    cache::manage(&lib, &ctx, input.get("ids"))
                } else {
                    cache::operation(&lib, &ctx, &input["options"], input["clean"] == true)
                }
            }
            "patchOffer" => Ok(components::patches::offer(&input).unwrap_or_default()),
            "patchAssess" => components::patches::assess(
                &input["candidate"],
                Path::new(text("root")),
                &AtomicBool::new(input["cancelled"] == true),
            ),
            "patchRecord" => Ok(components::patches::describe(
                &input["candidate"],
                &input["result"],
            )
            .unwrap_or_default()),
            "compatibility" => Ok(components::compatibility(
                &input,
                &components::patches::Index::read(&lib.profile),
            )),
            "requirements" => Ok(components::model_requirements(&input).unwrap_or_default()),
            "select" => lib.select(dir, &input["selection"]),
            "import" => lib.import_package(&input, &AtomicBool::new(false)),
            "profile" => lib.game_profile(dir),
            "savePolicies" => lib.save_policies(dir, &input["patch"]),
            "normalize" => Ok(components::normalize_policies(
                &input["policies"],
                &input["selected"],
                input["opti"].as_str(),
            )),
            "policy" => components::validate_policy(text("component"), &input["entry"]),
            "describe" => Ok(components::describe_engine(
                text("component"),
                &input["package"],
            )),
            "url" => Ok(components::project_url(&input)
                .map(Value::String)
                .unwrap_or_default()),
            "view" => Ok(Value::String(lib.payload.to_string_lossy().into_owned())),
            _ => return Err(Error::from_reason("Unknown component operation")),
        };
        result
            .map(|r| r.to_string())
            .map_err(|e| Error::from_reason(e.to_string()))
    }
    fn resolve(&mut self, _env: Env, s: String) -> Result<String> {
        Ok(s)
    }
}
#[napi]
pub fn library_action(profile: String, name: String, input: String) -> AsyncTask<LibraryTask> {
    AsyncTask::new(LibraryTask(profile, name, input))
}
