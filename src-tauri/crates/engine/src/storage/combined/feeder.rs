use super::*;
use crate::{
    library::inspection::scan_source,
    storage::apply::{install_feeder, prepare_feeder, reshade_setup},
};

pub(super) fn deploy(
    tx: &mut Transaction,
    config: &Value,
    model: Option<&Value>,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let payload = Path::new(text(&config["payloadDir"]));
    let mut source = scan_source(payload);
    if source["ok"] != true || !source["feeder"].is_object() {
        return Err(rejected(
            "errFeederSupportMissing",
            "缺少 Feeder 配套运行库，请先准备组件。",
        ));
    }
    if let Some(model) = model {
        let files = source["payload"]
            .as_array_mut()
            .ok_or(JournalError::Invalid)?;
        files.retain(|f| !text(&f["name"]).eq_ignore_ascii_case("nvngx_dlssnr.dll"));
        files.push(
            json!({"name":"nvngx_dlssnr.dll","path":model["filePath"],"version":model["version"]}),
        );
        source["hasNeuralRendering"] = json!(true);
    }
    prepare_feeder(tx, config, &mut source, log)?;
    let mut options = config.clone();
    let api = text(&config["api"]);
    let label = config["apiLabel"].as_str().unwrap_or("DirectX 12");
    let bits = config["bitness"].as_u64().unwrap_or(64);
    let dir = Path::new(text(&config["exePath"]))
        .parent()
        .ok_or(JournalError::Unsafe)?;
    let hook = enhanced::select_safe_reshade_hook(
        dir,
        api,
        label,
        config["reshadeProxy"].as_str().unwrap_or("dxgi"),
        Some(tx),
    )?;
    options["reshadeProxy"] = json!(hook["proxy"].as_str().unwrap_or("dxgi"));
    options["route"] = json!("feeder");
    options["reshadeSetup"] = json!(reshade_setup(payload));
    options["source"] = source;
    let mut manifest = install_feeder(tx, &options, log)?;
    set_profile(&mut manifest, config);
    tx.save_manifest(&manifest)?;
    let wrapper = if matches!(api, "ddraw" | "d3d8" | "d3d9") {
        "dgVoodoo2 + "
    } else {
        ""
    };
    let optical = if options["source"]["feeder"]["lumeniteRoot"].is_string() {
        "LumeniteFX Kernel 2.0 光流"
    } else {
        "vort_Motion 光流"
    };
    let host = if bits == 32 {
        " + host64 跨进程桥接"
    } else {
        ""
    };
    Ok(json!(format!(
        "{bits}位 {label} ({wrapper}Feeder + {optical}{host})"
    )))
}
