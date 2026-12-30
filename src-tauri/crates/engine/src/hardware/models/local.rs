use super::{Error, Result, catalog, compatibility, inspect, normalize, text};
use crate::{components, runtime, storage};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io,
    path::Path,
};
use tempfile::NamedTempFile;

const FILE_NAME: &str = "nvngx_dlssnr.dll";

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        let code = match error.kind() {
            _ if matches!(error.raw_os_error(), Some(32 | 33)) => "EBUSY",
            io::ErrorKind::NotFound => "ENOENT",
            io::ErrorKind::PermissionDenied => "EACCES",
            io::ErrorKind::InvalidInput => "EINVAL",
            io::ErrorKind::AlreadyExists => "EEXIST",
            io::ErrorKind::NotADirectory => "ENOTDIR",
            io::ErrorKind::IsADirectory => "EISDIR",
            io::ErrorKind::StorageFull => "ENOSPC",
            _ => "EIO",
        };
        Self::new(code, error.to_string())
    }
}

pub fn index(profile: &Path) -> Result<Vec<Value>> {
    let file = storage::checked_child(profile, "neural-models/index.json")?;
    let contents = match fs::read_to_string(file) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => return Err(error.into()),
    };
    serde_json::from_str(contents.strip_prefix('\u{feff}').unwrap_or(&contents)).map_err(|_| {
        Error::new(
            "errProfileCorrupt",
            "neural-models/index.json 格式损坏，请修复后再导入。",
        )
    })
}

fn package_sources(profile: &Path, sources: &mut Vec<Value>) -> Result<()> {
    let error = |e: anyhow::Error| Error::new("errComponentLibrary", e.to_string());
    let library = components::Library::new(profile, Path::new(""));
    let catalog = library.catalog().map_err(error)?;
    let packages = catalog["packages"].as_array().expect("validated catalog");
    for package in packages.iter().filter(|p| p["component"] == "dlss-nr") {
        let expected = package["files"]
            .as_array()
            .ok_or_else(|| Error::new("errComponentLibrary", "组件记录损坏：catalog.json"))?
            .iter()
            .find(|file| file["rel"] == FILE_NAME)
            .and_then(|f| text(&f["sha256"]));
        let Some(sha) = expected else {
            continue;
        };
        if sources.iter().any(|m| m["sha256"] == sha) {
            continue;
        }
        let directory = library.directory(package).map_err(error)?;
        let file = components::safe(&directory, FILE_NAME).map_err(error)?;
        let mut info = inspect(&file, false);
        if info["valid"] == true && info["sha256"] == sha {
            info["sourceType"] = "统一组件库".into();
            info["bundled"] = false.into();
            sources.push(info);
        }
    }
    Ok(())
}

fn local(info: &Value, entry: &Value, gpu: &str) -> Value {
    let compat = compatibility(info, gpu);
    let sha = info["sha256"].as_str().expect("verified digest");
    let mut value = if entry.is_object() {
        entry.clone()
    } else {
        json!({})
    };
    value["id"] = info["modelId"].clone();
    value["aliases"] = json!([
        format!("custom-{}", &sha[..8]),
        format!("custom-{}", &sha[..12])
    ]);
    if !entry["upstreamRepo"].is_string() {
        value["name"] = text(&info["name"])
            .or_else(|| text(&entry["name"]))
            .or_else(|| text(&info["modelName"]))
            .unwrap_or_default()
            .into();
    }
    value["role"] = text(&entry["role"]).unwrap_or("custom").into();
    for key in [
        "version",
        "sha256",
        "size",
        "architectures",
        "smCounts",
        "bundled",
        "filePath",
        "sourceType",
    ] {
        value[key] = info[key].clone();
    }
    value["availableOnDisk"] = true.into();
    value["importedAt"] = json!(text(&info["importedAt"]));
    value["description"] = text(&info["notes"])
        .or_else(|| text(&entry["description"]))
        .unwrap_or("已读取本地文件；性能和游戏兼容性需实测。")
        .into();
    value["compatStatus"] = compat["status"].clone();
    value["compatBadge"] = compat["badge"].clone();
    value["compatReason"] = compat["reason"].clone();
    value
}

fn missing(entry: &Value) -> Value {
    let mut value = entry.clone();
    let bundled = entry["id"] == "310.8.SF-v2";
    let downloadable = bundled || entry["downloadId"].is_string();
    let size = if bundled {
        runtime::catalog()["packs"]
            .as_array()
            .and_then(|items| items.iter().find(|p| p["id"] == "nr-3108"))
            .and_then(|p| p["size"].as_u64())
    } else {
        entry["downloadSize"].as_u64()
    };
    value["availableOnDisk"] = false.into();
    value["filePath"] = Value::Null;
    value["downloadable"] = downloadable.into();
    value["downloadSize"] = size.unwrap_or_default().into();
    value["compatStatus"] = "untested".into();
    value["compatBadge"] = "未导入".into();
    value["compatReason"] = if downloadable {
        "下载入库后可查看本地 DLL 的架构校验结果。"
    } else {
        "仅为历史目录记录；本地无匹配文件，未进行二进制校验。"
    }
    .into();
    value
}

pub fn list(payload: Option<&Path>, profile: Option<&Path>, gpu: &str) -> Result<Vec<Value>> {
    let mut sources = Vec::new();
    let bundled = payload.map(|p| p.join("streamline").join(FILE_NAME));
    let cached = profile.map(|p| p.join("neural-models").join("bundled-310.8.SF-v2.dll"));
    for path in [bundled.as_ref(), cached.as_ref()].into_iter().flatten() {
        let mut info = inspect(path, false);
        if info["valid"] == true
            && (Some(path) != cached.as_ref() || info["sha256"] == catalog()[0]["sha256"])
        {
            info["sourceType"] = "配套版本 / 本地缓存".into();
            info["bundled"] = true.into();
            sources.push(info);
            break;
        }
    }
    if let Some(profile) = profile {
        // A stale or unavailable custom record must never override a verified
        // file. The index supplies display metadata only.
        for row in index(profile).unwrap_or_default() {
            let Some(file) = text(&row["filePath"]) else {
                continue;
            };
            let mut info = inspect(Path::new(file), false);
            if info["valid"] != true || sources.iter().any(|m| m["sha256"] == info["sha256"]) {
                continue;
            }
            for key in ["name", "notes", "importedAt"] {
                info[key] = row[key].clone();
            }
            info["sourceType"] = "用户手动导入".into();
            info["bundled"] = false.into();
            sources.push(info);
        }
        package_sources(profile, &mut sources)?;
    }
    let mut result = Vec::new();
    for entry in catalog() {
        let source = sources
            .iter()
            .find(|info| info["sha256"] == entry["sha256"]);
        result.push(match source {
            Some(info) => local(info, entry, gpu),
            None => missing(entry),
        });
    }
    for source in sources {
        if !result
            .iter()
            .any(|entry| entry["sha256"] == source["sha256"])
        {
            result.push(local(&source, &Value::Null, gpu));
        }
    }
    Ok(result)
}

fn timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn user_text<'a>(meta: &'a Value, prior: &'a Value, key: &str) -> Option<&'a str> {
    text(&meta[key])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| text(&prior[key]))
}

pub fn import(source: &Path, profile: &Path, meta: &Value) -> Result<Value> {
    if source.as_os_str().is_empty() || !source.exists() {
        return Err(Error::new("errModelFileNotFound", "未找到指定的模型文件"));
    }
    let info = inspect(source, true);
    if info["valid"] != true {
        let code = if matches!(
            info["kind"].as_str(),
            Some("dlss_sr" | "dlss_rr" | "dlss_fg")
        ) {
            "errNotNeuralRenderingModel"
        } else {
            "errInvalidNeuralModel"
        };
        let mut error = Error::new(
            code,
            text(&info["reason"]).unwrap_or("无效的 DLSS 5 神经渲染模型文件"),
        );
        error.details = Some(Box::new(info));
        return Err(error);
    }
    if let Some(expected) = text(&meta["expectedModelId"])
        && info["knownModel"]["id"] != normalize(expected)
    {
        return Err(Error::new(
            "errModelFingerprintMismatch",
            format!(
                "所选 DLL 与 {expected} 的目录指纹不符。如需导入这个文件，请在「组件库 → 导入」中按实际版本入库。"
            ),
        ));
    }
    let hash = info["sha256"].as_str().expect("verified model digest");
    let mut rows = index(profile)?;
    let previous = rows
        .iter()
        .find(|row| row["sha256"] == hash)
        .cloned()
        .unwrap_or_else(|| json!({}));
    let relative = format!("neural-models/{}/{FILE_NAME}", &hash[..16]);
    let target = storage::checked_child(profile, &relative)?;
    let parent = target.parent().expect("model directory");
    storage::verify_parents(parent)?;
    fs::create_dir_all(parent)?;
    storage::verify_parents(parent)?;
    // Validate the bytes that will actually be published. Do not truncate
    // an existing model or follow a link if a source changes mid-import.
    let mut stage = NamedTempFile::new_in(parent)?;
    let copied = io::copy(&mut File::open(source)?, stage.as_file_mut())?;
    stage.as_file().sync_all()?;
    if info["size"] != copied || storage::sha256(stage.path())? != hash {
        return Err(Error::new("ESTALE", "导入期间模型文件已更改，请重新选择。"));
    }
    storage::verify_parents(parent)?;
    storage::checked_child(profile, &relative)?;
    stage.persist(&target).map_err(|e| e.error)?;
    let mut record = previous.clone();
    record["id"] = info["modelId"].clone();
    record["modelId"] = info["modelId"].clone();
    record["name"] = json!(user_text(meta, &previous, "name").or_else(|| text(&info["modelName"])));
    record["notes"] = json!(user_text(meta, &previous, "notes"));
    for key in ["version", "size", "sha256", "architectures", "smCounts"] {
        record[key] = info[key].clone();
    }
    record["filePath"] = json!(target);
    record["importedAt"] = timestamp().into();
    rows.retain(|row| row["sha256"] != hash);
    rows.push(record.clone());
    let path = storage::checked_child(profile, "neural-models/index.json")?;
    storage::atomic_write(
        &path,
        &serde_json::to_vec_pretty(&rows).expect("JSON model index"),
        true,
    )?;
    Ok(record)
}
