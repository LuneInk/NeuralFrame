//! Public game maintenance operations shared by the native desktop and tests.
pub mod addons;
pub mod diagnostics;
#[cfg(test)]
mod legacy;
pub mod locations;
pub mod overlay;
pub mod reset;
use serde_json::{Value, json};
use std::path::Path;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn path(value: &Value) -> &Path {
    Path::new(text(value))
}
fn basename(file: &Path) -> &str {
    file.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}
