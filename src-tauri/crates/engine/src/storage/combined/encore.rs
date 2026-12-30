use super::*;
use crate::{
    components::Library,
    hardware::models,
    runtime,
    storage::{backend, encore},
};

pub(super) fn apply(
    tx: &mut Transaction,
    scan: &Value,
    options: &mut Value,
    existing: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let target = &scan["chosen"];
    let exe = Path::new(text(&target["path"]));
    let profile = Path::new(text(&options["userDataDir"]));
    encore::assert_target(tx.root(), scan, target, &options["gpuName"])?;
    let current = encore::inspect(tx.root(), scan, existing, Some(profile));
    if !text(&current["error"]).is_empty() {
        return Err(rejected("errEncoreConfig", text(&current["error"])));
    }
    let mut settings = current["settings"].clone();
    for (name, value) in options["encore"].as_object().into_iter().flatten() {
        settings[name] = value.clone();
    }
    for name in ["neuralMode", "mfgMode", "neuralModelId"] {
        if let Some(value) = options.get(name)
            && (name != "neuralModelId" || !text(value).is_empty())
        {
            settings[name] = value.clone();
        }
    }
    let selected = encore::selected(&settings)?;
    let mut model = None;
    let mut download = Value::Null;
    if selected.contains(&"nr") {
        if options["nvidiaPresent"] == false {
            return Err(rejected(
                "errNeuralGpuUnsupported",
                "此安装方式需要 NVIDIA 显卡运行 DLSS 神经渲染。已检测到的显示适配器均非 NVIDIA。",
            ));
        }
        let id = text(&settings["neuralModelId"]);
        let exclude = existing.is_object()
            && !text(&options["route"]).is_empty()
            && (!target_matches(tx.root(), scan, existing)
                || options["route"] != existing["route"]
                || existing["game"]["api"] != target["api"]);
        model = resources::selected_model(tx, scan, options, id, exclude)?;
        if let Some(found) = &model {
            encore::assert_model_version(text(&found["version"]))?;
            let file = Path::new(text(&found["filePath"]));
            let inspected = models::inspect(file, true);
            let support = models::compatibility(&inspected, text(&options["gpuName"]));
            if inspected["valid"] != true
                || inspected["sha256"] != found["sha256"]
                || support["compatible"] != true
            {
                return Err(rejected(
                    "errModelNotOnDisk",
                    support["reason"]
                        .as_str()
                        .unwrap_or("神经模型校验失败，请重新预览。"),
                ));
            }
        } else if id != "310.8.SF-v2" {
            download=models::action("download",&json!({"id":id,"gpuName":options["gpuName"],"expectedSha256":options["neuralModelSha256"]}))
                .map_err(|err|rejected(err.code,err.message))?;
            if download.is_null() {
                return Err(rejected(
                    "errModelNotOnDisk",
                    "请先在模型库下载或导入所选神经渲染模型。",
                ));
            }
            encore::assert_model_version(text(&download["version"]))?;
        }
    }
    let library = Library::new(profile, Path::new(text(&options["resources"])));
    let mut request = options.clone();
    request["neuralMode"] = settings["neuralMode"].clone();
    request["encore"] = settings.clone();
    let need = json!({"kind":"enhanced","route":"encore","target":target,"scan":scan,"config":request,
        "reuseSr":selected.contains(&"sr")&&encore::existing_sr(tx,exe)?.is_some(),"reuseProxy":current["installed"]==true&&options.get("encorePackageId").is_none(),
        "customModel":model.is_some(),"modelDownload":download});
    runtime::Cache::new(&library).require(&need)?;
    if selected.contains(&"nr") && model.is_none() {
        return Err(rejected("errModelNotOnDisk", "请先准备所选神经渲染模型。"));
    }
    options["route"] = json!("encore");
    options["model"] = json!(model);
    options["encoreSettings"] = settings;
    backend::install(tx, scan, options, log)?;
    Ok(json!({"ok":true,"restartRequired":true}))
}
