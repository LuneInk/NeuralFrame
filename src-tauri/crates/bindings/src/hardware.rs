//! Asynchronous probes for consumers that still run in a Node worker.
use napi::{Env, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use neuralframe_engine::hardware;
use serde_json::json;

#[napi]
pub fn inspect_runtime(operation: String, input: String) -> Result<String> {
    let data = serde_json::from_str(&input).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    hardware::runtime::evaluate(&operation, &data)
        .map(|v| v.to_string())
        .map_err(|e| napi::Error::from_reason(e.to_string()))
}

#[napi]
pub fn feeder_config(operation: String, input: String) -> Result<String> {
    use hardware::enhanced::ini::*;
    use serde_json::Value;
    let args: Value =
        serde_json::from_str(&input).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    let arg = |i: usize| args[i].as_str().unwrap_or_default();
    let source = arg(0);
    let provider = args[1].as_u64().unwrap_or(2) as u32;
    let value = match operation.as_str() {
        "getIni" => json!(get(source, arg(1), arg(2))),
        "setIni" => set(source, arg(1), arg(2), arg(3)).into(),
        "setEarlyAddon" => set_early_addon(source, arg(1), args[2] == true).into(),
        "enableAddons" => enable_addons(
            source,
            &args[1]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>(),
        )
        .into(),
        "configureGameReShade" => configure_game_reshade(source, provider).into(),
        "configureHostReShade" => configure_host_reshade(source).into(),
        "configureConsumer" => {
            configure_consumer(source, args[1]["host"] == true, args[1]["xenia"] == true).into()
        }
        "configurePreset" => configure_preset(source, provider, args[2]["xenia"] == true).into(),
        "configureFeed" => configure_feed(source).into(),
        "configureDgVoodoo" => configure_dg_voodoo(
            source,
            args[1]["bitness"].as_u64().unwrap_or(64) as u32,
            args[1]["preserveExisting"] == true,
        )
        .into(),
        "configureSearchPath" => configure_search_path(source, arg(1)).into(),
        "presetPath" => json!(preset_path(std::path::Path::new(source), arg(1))),
        "readText" => read(std::path::Path::new(source)).into(),
        "editIniField" => {
            let mut created = args[4]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let text = edit_field(source, arg(1), arg(2), args[3].as_str(), &mut created);
            json!({"text":text,"created":created})
        }
        _ => return Err(napi::Error::from_reason("Unknown Feeder setting")),
    };
    Ok(value.to_string())
}

#[napi]
pub fn inspect_enhanced(operation: String, input: String) -> Result<String> {
    let data = serde_json::from_str(&input).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    hardware::enhanced::inspect(&operation, &data)
        .map(|v| v.to_string())
        .map_err(|e| napi::Error::from_reason(e.to_string()))
}

#[napi]
pub fn neural_model(operation: String, input: String) -> Result<String> {
    let data = serde_json::from_str(&input).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    Ok(match hardware::models::action(&operation, &data) {
        Ok(value) => json!({"ok":true,"value":value}),
        Err(error) => {
            json!({"ok":false,"code":error.code,"message":error.message,"details":error.details})
        }
    }
    .to_string())
}

#[napi]
pub fn inspect_neural_buffer(
    bytes: napi::bindgen_prelude::Buffer,
    name: String,
    fatbin: bool,
) -> Result<String> {
    hardware::models::inspect_buffer(&bytes, std::path::Path::new(&name), fatbin)
        .map(|v| v.to_string())
        .map_err(crate::failure)
}

pub enum Probe {
    Hardware,
    Environment,
}

impl Task for Probe {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> Result<Self::Output> {
        let snapshot = match self {
            Self::Hardware => hardware::probe(),
            Self::Environment => hardware::environment(),
        };
        Ok(snapshot.to_string())
    }

    fn resolve(&mut self, _: Env, value: String) -> Result<Self::JsValue> {
        Ok(value)
    }
}

#[napi]
pub fn probe_hardware() -> AsyncTask<Probe> {
    AsyncTask::new(Probe::Hardware)
}

#[napi]
pub fn probe_environment() -> AsyncTask<Probe> {
    AsyncTask::new(Probe::Environment)
}

#[napi]
pub fn hardware_policy(operation: String, input: String) -> Result<String> {
    let data = serde_json::from_str(&input).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    hardware::policy::evaluate(&operation, &data)
        .map(|v| v.to_string())
        .ok_or_else(|| napi::Error::from_reason("Unknown hardware policy"))
}

#[napi]
pub fn evaluate_hardware_requirements(input: String) -> Result<String> {
    let data: serde_json::Value =
        serde_json::from_str(&input).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    let root = data["systemRoot"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(std::path::Path::new);
    let checks = hardware::requirements::evaluate(&data["context"], &data["environment"], root);
    Ok(serde_json::Value::Array(checks).to_string())
}
