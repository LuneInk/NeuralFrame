//! Encore binary identity, editable JSONC settings, and grouped-file ownership.
pub mod config;
mod document;
mod install;
use super::{
    journal::{JournalError, child, key, rel_path},
    sha256,
    transaction::Transaction,
    wuwa,
};
use crate::{
    components,
    library::{compatibility, routes},
};
use anyhow::{Result, ensure};
pub use install::{assert_model_version, assert_target, existing_sr, install, selected};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const CONFIG: &str = "rtx-encore.jsonc";
pub const PROXIES: [&str; 4] = ["version.dll", "dinput8.dll", "winmm.dll", "dxgi.dll"];

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn fail(message: impl Into<String>) -> anyhow::Error {
    JournalError::Rejected("errEncore", message.into()).into()
}
fn config_error(message: impl Into<String>) -> anyhow::Error {
    JournalError::Rejected("errEncoreConfig", message.into()).into()
}
fn receipt(file: &Path, expected: &Value) -> bool {
    file.symlink_metadata().is_ok_and(|meta| meta.is_file())
        && text(expected).len() == 64
        && sha256(file).is_ok_and(|hash| expected == &hash)
}
fn chosen(scan: &Value, selected: Option<&Value>) -> Value {
    let mut target = selected.unwrap_or(&scan["chosen"]).clone();
    if !target.is_object() {
        target = json!({})
    }
    if target["hasNativeFg"].is_null() {
        target["hasNativeFg"] = json!(routes::native_fg_present(scan))
    }
    target
}
fn target_issue(root: &Path, target: &Value) -> Option<&'static str> {
    routes::encore_reason(target).or_else(|| {
        let exe = target["path"].as_str().map(Path::new);
        if !compatibility::has_anti_cheat(root, exe) {
            return None;
        }
        let mut guarded = target.clone();
        guarded["antiCheatWarning"] = json!(true);
        routes::encore_reason(&guarded)
    })
}

fn installed_engine(
    root: &Path,
    manifest: &Value,
    user_data: Option<&Path>,
) -> Option<(Value, PathBuf)> {
    let data = &manifest["encore"];
    let proxy = text(&data["proxy"]);
    if manifest["route"] != "encore" || !PROXIES.contains(&proxy) {
        return None;
    }
    let exe = child(root, text(&manifest["game"]["exe"])).ok()?;
    let path = exe.parent()?.join(proxy);
    let rel = rel_path(root, &path).ok()?;
    let hash = &data["files"][&rel];
    let mut found = components::engine_info("encore", text(hash));
    if found["verified"] != true
        && let Some(profile) = user_data
    {
        let index = components::patches::Index::read(profile);
        found = components::info("encore", index.engine("encore", text(hash)));
    }
    if !found["version"].is_string() {
        found["version"] = data["version"].clone()
    }
    found["packageId"] = data["packageId"].clone();
    found["sha256"] = hash.clone();
    Some((found, path))
}

fn inspect_settings(root: &Path, path: &Path, manifest: &Value) -> Result<Value> {
    let file = path.parent().ok_or(JournalError::Unsafe)?.join(CONFIG);
    let file = child(root, &rel_path(root, &file)?)?;
    ensure!(
        file.metadata()?.len() <= document::MAX_BYTES as u64,
        fail("Encore 配置超过读取上限。")
    );
    let mut settings = config::read(&fs::read_to_string(file)?)?;
    if manifest["encore"]["runtimeFiles"].is_array() {
        settings["runtimeFiles"] = manifest["encore"]["runtimeFiles"].clone()
    }
    if manifest["neuralRendering"]["modelId"].is_string() {
        settings["neuralModelId"] = manifest["neuralRendering"]["modelId"].clone()
    }
    if settings["neuralMode"] != "off" && manifest["neuralRendering"]["mode"] == "legacy" {
        settings["neuralMode"] = json!("legacy")
    }
    Ok(settings)
}

pub fn inspect(root: &Path, scan: &Value, manifest: &Value, user_data: Option<&Path>) -> Value {
    let mut target = chosen(scan, None);
    let path = PathBuf::from(text(&target["path"]));
    target["launcherProtected"] = json!(wuwa::game_root(root, &path).is_some());
    let reason = target_issue(root, &target);
    let recommended = components::recommended("encore");
    let mut out = json!({"available":reason.is_none(),"reason":reason,"version":recommended["version"],"engine":recommended,
        "recommendedVersion":recommended["version"],"capabilities":recommended["capabilities"],
        "exePath":target["path"],"installed":false,"settings":config::defaults(),
        "hasNativeDlss":target["hasNativeDlss"].as_bool().unwrap_or_else(||routes::native_dlss_present(scan))});
    if manifest["route"] != "encore"
        || path.as_os_str().is_empty()
        || !child(root, text(&manifest["game"]["exe"])).is_ok_and(|exe| key(&exe) == key(&path))
    {
        return out;
    }
    out["installed"] = json!(true);
    let data = &manifest["encore"];
    if data.get("proxy").is_some() {
        out["proxy"] = data["proxy"].clone()
    }
    let proxy = installed_engine(root, manifest, user_data);
    let mut engine = proxy
        .as_ref()
        .map(|(engine, _)| engine.clone())
        .unwrap_or_else(|| json!({"verified":false,"compatible":false,"version":data["version"]}));
    if let Some((_, file)) = &proxy
        && (engine["verified"] != true || !receipt(file, &engine["sha256"]))
    {
        engine["verified"] = json!(false);
        engine["compatible"] = json!(false);
        engine["recommended"] = json!(false);
        engine["capabilities"] = json!({});
        engine["label"] = json!("配套文件缺失或已变化");
        engine["reason"] = json!("Encore 加载器缺失或已被修改，请重新预览安装。");
    }
    out["version"] = engine["version"].clone();
    out["capabilities"] = if engine["verified"] == true {
        engine["capabilities"].clone()
    } else {
        json!({})
    };
    let mut files = data["reusedFiles"].as_object().cloned().unwrap_or_default();
    if let Some(owned) = data["files"].as_object() {
        files.extend(owned.clone())
    }
    out["filesPresent"] = json!(
        engine["verified"] == true
            && !files.is_empty()
            && files.iter().all(|(rel, hash)| {
                let Ok(file) = child(root, rel) else {
                    return false;
                };
                if proxy.as_ref().is_some_and(|(_, p)| key(&file) == key(p)) {
                    return true;
                }
                if file
                    .file_name()
                    .is_some_and(|s| s.eq_ignore_ascii_case(CONFIG))
                {
                    return file.is_file();
                }
                receipt(&file, hash)
            })
    );
    out["engine"] = engine;
    match inspect_settings(root, &path, manifest) {
        Ok(settings) => out["settings"] = settings,
        Err(err) => out["error"] = json!(err.to_string()),
    }
    out
}

pub fn check_preview(dir: &Path, rows: &[Value], kind: &str) -> Result<()> {
    if !matches!(kind, "component-update" | "component-rollback") {
        return Ok(());
    }
    let Some(manifest) = Transaction::begin_restore(dir, true)?.active_manifest()? else {
        return Ok(());
    };
    if manifest["route"] != "encore" {
        return Ok(());
    }
    for row in rows
        .iter()
        .filter(|r| r["scope"] == "game" && r["action"] != "keep")
    {
        let rel = text(&row["rel"]);
        let expected = &manifest["encore"]["files"][rel];
        if expected.is_string()
            && Path::new(rel)
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("dll") || s.eq_ignore_ascii_case("asi"))
        {
            ensure!(
                &row["after"]["sha256"] == expected,
                fail(format!(
                    "Encore 配套组件由安装路线统一管理，请通过画质与补帧页修改：{rel}"
                ))
            );
        }
    }
    Ok(())
}
