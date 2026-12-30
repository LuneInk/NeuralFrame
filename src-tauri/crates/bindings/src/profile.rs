use napi::{Error, Result};
use napi_derive::napi;
use neuralframe_engine::profile;
use serde_json::Value;
use std::path::Path;

#[napi]
pub fn import_poster(source: String, destination: String) -> Result<()> {
    neuralframe_engine::artwork::import(Path::new(&source), Path::new(&destination))
        .map_err(super::failure)
}

#[napi]
pub fn profile_channels() -> Vec<String> {
    profile::CHANNELS.iter().map(|s| s.to_string()).collect()
}
#[napi]
pub fn load_profile(file: String) -> Result<String> {
    profile::load(Path::new(&file))
        .map(|v| v.to_string())
        .map_err(Error::from_reason)
}
#[napi]
pub fn profile_action(channel: String, data: String) -> Result<String> {
    let mut request: Value =
        serde_json::from_str(&data).map_err(|e| Error::from_reason(e.to_string()))?;
    let state = request["state"].take();
    profile::action(
        &channel,
        request["args"]
            .as_array()
            .ok_or_else(|| Error::from_reason("Invalid arguments"))?,
        state,
        &request["context"],
    )
    .map(|v| v.to_string())
    .map_err(Error::from_reason)
}
