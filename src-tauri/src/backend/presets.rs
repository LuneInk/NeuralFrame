use super::*;
use neuralframe_engine::preset;
use std::{fs::File, io::Read};

fn file_name(value: &str) -> String {
    let mut len = 0;
    let part: String = value
        .chars()
        .map(|c| {
            if c < ' ' || "<>:\"/\\|?*".contains(c) {
                '-'
            } else {
                c
            }
        })
        .take_while(|c| {
            len += c.len_utf16();
            len <= 60
        })
        .collect();
    format!(
        "NeuralFrame-{}.json",
        if part.is_empty() { "preset" } else { &part }
    )
}
fn request(app: &AppHandle, channel: &str, input: &Value, english: bool) -> Result<Value> {
    let export = channel == "preset-export";
    let title = match (export, english) {
        (true, true) => "Export configuration preset",
        (true, false) => "导出配置预设",
        (false, true) => "Import configuration preset",
        (false, false) => "导入配置预设",
    };
    let mut options =
        json!({"title":title,"filters":[{"name":"NeuralFrame preset","extensions":["json"]}]});
    let mut encoded = String::new();
    if export {
        let preset = preset::parse(&serde_json::to_vec(input)?)?;
        encoded = preset::encode(&preset)?;
        options["defaultPath"] = json!(
            dirs::document_dir()
                .unwrap_or_else(|| desktop::profile_dir(app))
                .join(file_name(preset["name"].as_str().unwrap_or_default()))
        );
    } else {
        options["properties"] = json!(["openFile"])
    }
    let picked = platform::request(app, if export { "save" } else { "pick" }, options)?;
    let file = if export {
        &picked["filePath"]
    } else {
        &picked["filePaths"][0]
    };
    let Some(path) = file
        .as_str()
        .filter(|s| !s.is_empty() && picked["canceled"] != true)
    else {
        return Ok(json!({"ok":false,"cancelled":true}));
    };
    if export {
        storage::atomic_write(Path::new(path), encoded.as_bytes(), true)?;
        return Ok(json!({"ok":true,"file":path}));
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > preset::MAX as u64 {
        bail!("预设文件超过大小限制")
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(preset::MAX as u64 + 1).read_to_end(&mut bytes)?;
    Ok(json!({"ok":true,"preset":preset::parse(&bytes)?}))
}
pub(crate) fn dialog(app: &AppHandle, channel: &str, input: &Value, english: bool) -> Value {
    request(app, channel, input, english)
        .unwrap_or_else(|e| json!({"ok":false,"message":e.to_string()}))
}
