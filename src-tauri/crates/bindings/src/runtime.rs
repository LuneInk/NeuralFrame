use napi::{Error, Result};
use napi_derive::napi;
#[napi]
pub fn parse_preset(data: String) -> Result<String> {
    let value = neuralframe_engine::preset::parse(data.as_bytes())
        .map_err(|e| Error::from_reason(e.to_string()))?;
    neuralframe_engine::preset::encode(&value).map_err(|e| Error::from_reason(e.to_string()))
}

#[napi]
pub fn required_packs(options: String) -> Result<Vec<String>> {
    let request = serde_json::from_str(&options).map_err(|e| Error::from_reason(e.to_string()))?;
    neuralframe_engine::runtime::required(&request).map_err(|e| Error::from_reason(e.to_string()))
}
