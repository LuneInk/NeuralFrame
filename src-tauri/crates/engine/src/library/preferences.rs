//! Windows profile compatibility. The short SHA-1 key is only a legacy
//! storage identifier for posters and scans, never a content trust decision.
use super::{inspection::renderer::Api, key};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub(super) fn hash_path(text: &str) -> String {
    use sha1::{Digest, Sha1};
    let bytes = Sha1::digest(text.as_bytes());
    format!(
        "{:016x}",
        u64::from_be_bytes(bytes[..8].try_into().unwrap())
    )
}

pub fn key_for(dir: &Path) -> String {
    hash_path(&key(dir).to_string_lossy())
}

fn relative(from: &Path, to: &Path) -> PathBuf {
    let common = from.iter().zip(to).take_while(|(a, b)| a == b).count();
    if common == 0 {
        return to.to_owned();
    }
    let mut path = PathBuf::new();
    for _ in from.iter().skip(common) {
        path.push("..");
    }
    path.extend(to.iter().skip(common));
    path
}

pub fn preference_key(dir: &Path, exe: Option<&Path>) -> String {
    use sha2::{Digest, Sha256};
    let root = key(dir);
    let Some(exe) = exe else {
        return root.to_string_lossy().into_owned();
    };
    let rel = relative(&root, &key(exe));
    let mut hash = Sha256::new();
    hash.update(root.to_string_lossy().as_bytes());
    hash.update([0]);
    hash.update(rel.to_string_lossy().as_bytes());
    format!("{:x}", hash.finalize())
}

pub fn read_preference<'a>(map: &'a Value, dir: &Path, exe: Option<&Path>) -> Option<&'a Value> {
    map.get(preference_key(dir, exe))
}

pub fn write_preference(
    map: &mut Value,
    dir: &Path,
    exe: Option<&Path>,
    value: Value,
    default: &Value,
) {
    if !map.is_object() {
        *map = json!({});
    }
    let slot = preference_key(dir, exe);
    if &value == default {
        map.as_object_mut().unwrap().remove(&slot);
    } else {
        map[slot] = value;
    }
}

fn renderer(name: &str) -> Option<Api> {
    Some(match name {
        "ddraw" => Api::Ddraw,
        "d3d8" => Api::Dx8,
        "d3d9" => Api::Dx9,
        "d3d10" => Api::Dx10,
        "d3d11" => Api::Dx11,
        "d3d12" => Api::Dx12,
        "vulkan" => Api::Vulkan,
        "opengl" => Api::OpenGl,
        _ => return None,
    })
}

pub fn valid_api(name: &str) -> bool {
    name == "auto" || renderer(name).is_some()
}

pub fn api_preference<'a>(state: &'a Value, dir: &Path, exe: &Path) -> &'a str {
    read_preference(&state["apiOverrides"], dir, Some(exe))
        .and_then(Value::as_str)
        .filter(|s| valid_api(s))
        .unwrap_or("auto")
}

pub fn reshade_proxy(state: &Value, dir: &Path, exe: &Path) -> &'static str {
    if read_preference(&state["reshadeProxy"], dir, Some(exe)).is_some_and(|s| s == "d3d11") {
        "d3d11"
    } else {
        "dxgi"
    }
}

/// Overlay the selected renderer without altering the recorded detection.
pub fn effective(exe: &Value, value: &str) -> Value {
    if !exe.is_object() {
        return Value::Null;
    }
    let mut target = exe.clone();
    if let Some(api) = renderer(value)
        .or_else(|| (value == "dxgi" && exe["api"] != "dxgi").then_some(Api::Dx11Or12))
    {
        target["api"] = json!(api.code());
        target["apiLabel"] = json!(api.label());
    }
    target["dx12"] = json!(target["apiLabel"] == "DirectX 12");
    target
}

pub fn with_game_api(scan: &Value, value: &str) -> Value {
    let mut current = scan.clone();
    if current["chosen"].is_object() && !matches!(value, "" | "auto") {
        current["chosen"] = effective(&scan["chosen"], value);
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_windows_profile_keys() {
        let dir = Path::new("D:/游戏/Example");
        let exe = Path::new(r"d:\游戏\EXAMPLE\Bin\Example.EXE");
        assert_eq!(key_for(dir), "7650dcac00b6579e");
        let trailing = Path::new(r"D:\游戏\Example\");
        assert_eq!(key_for(dir), key_for(trailing));
        assert_eq!(
            preference_key(dir, Some(exe)),
            preference_key(trailing, Some(exe))
        );
        assert_eq!(preference_key(Path::new("D:/"), None), r"d:\");
        assert_eq!(
            preference_key(Path::new(r"\\Server\Share\"), None),
            r"\\server\share\"
        );
        assert_eq!(
            preference_key(dir, Some(exe)),
            "8be89ee8c7783c74641964f9484150a068e5dddd19b199116af1339936468841"
        );
        let mut state = json!({});
        write_preference(
            &mut state["apiOverrides"],
            dir,
            Some(exe),
            json!("d3d11"),
            &json!("auto"),
        );
        assert_eq!(api_preference(&state, dir, exe), "d3d11");
        write_preference(
            &mut state["apiOverrides"],
            dir,
            Some(exe),
            json!("auto"),
            &json!("auto"),
        );
        assert_eq!(state["apiOverrides"], json!({}));
    }
}
