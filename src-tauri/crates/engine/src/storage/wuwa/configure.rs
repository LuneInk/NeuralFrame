//! Launcher-protected games use the adjacent standalone path. No generic
//! route may replace the game's own graphics runtime on this path.
mod binaries;
mod guard;
mod layout;
mod profile;
#[cfg(test)]
mod tests;
use super::*;
use crate::hardware::models;
use anyhow::ensure;
use guard::Snapshot;
use ownership::Ownership;
const LICENSE: &str = "MFG-Unlocker-LICENSE.txt";

fn enabled(value: &Value) -> bool {
    !matches!(text(value), "" | "off")
}
fn tracked(tx: &Transaction, manifest: &Value, path: &Path) -> bool {
    manifest["route"] == "wuwa-proxy"
        && !matches!(ownership::tracked(tx, manifest, path), (false, None))
}
fn save_off(
    tx: &mut Transaction,
    initial: &Snapshot,
    manifest: &mut Value,
    config: &Value,
) -> Result<Value> {
    let id = models::normalize(text(&config["neuralModelId"]));
    if config["neuralMode"] == "off"
        && !id.is_empty()
        && manifest["neuralRendering"]["rememberedModelId"] != id
    {
        let record = &mut manifest["neuralRendering"];
        if !record.is_object() {
            *record = json!({});
        }
        record["mode"] = json!("off");
        record["modelId"] = Value::Null;
        record["rememberedModelId"] = json!(id);
        record["updatedAt"] =
            json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        initial.validate(tx)?;
        tx.save_manifest(manifest)?;
    }
    Ok(json!({"ok":true,"hardwareProfile":config["hardwareProfile"]}))
}

pub fn configure(
    tx: &mut Transaction,
    root: &Path,
    scan: &Value,
    config: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    profile::validate(config)?;
    let nr = &config["neuralMode"];
    let fg = &config["mfgMode"];
    let any = enabled(nr) || enabled(fg);
    let disabling = *nr == "off" || *fg == "off";
    let advanced = config["mfgAdvanced"]
        .as_object()
        .is_some_and(|v| !v.is_empty());
    let switch = config.get("mfgPackageId").is_some();
    if enabled(nr) && config["nvidiaPresent"] == false {
        return Err(crate::review::rejected(
            "errNeuralGpuUnsupported",
            "此安装方式需要 NVIDIA 显卡运行 DLSS 神经渲染。已检测到的显示适配器均非 NVIDIA。",
        ));
    }
    ensure!(
        !enabled(fg) || config["nvidiaPresent"] != false,
        fail("鸣潮独立加载器的 NVIDIA DLSS-G 设置需要 NVIDIA 显卡。")
    );
    let target = &scan["chosen"];
    let exe = child(root, CLIENT)?;
    tx.relative(&exe)?;
    ensure!(
        key(&exe) == key(Path::new(text(&target["path"]))),
        fail("请将鸣潮的目标程序设为 Client-Win64-Shipping.exe。")
    );
    let label = text(&target["apiLabel"]);
    ensure!(
        !any || (target["bitness"] == 64
            && matches!(text(&target["api"]), "dxgi" | "vulkan")
            && !label.ends_with("DirectX 10")
            && !label.ends_with("DirectX 11")),
        fail("鸣潮独立加载器需要 64 位 DirectX 12 或 Vulkan 渲染程序。")
    );
    let previous = tx.active_manifest()?;
    let mut manifest =
        tx.begin_manifest_from(&exe, text(&target["api"]), true, previous.clone())?;
    let raw = previous.unwrap_or_default();
    ensure!(
        matches!(text(&manifest["route"]), "" | "wuwa-proxy"),
        fail("鸣潮仍有旧部署记录，请先在 NeuralFrame 中还原原始文件，再应用独立加载配置。")
    );
    let initial = Snapshot::capture(tx, root, &raw)?;
    initial.authorize(tx, &raw, config)?;
    let profile_dir = config["userDataDir"].as_str().map(Path::new);
    let existing = initial
        .owners
        .hash
        .as_deref()
        .map(|hash| {
            identify_engine(hash, &manifest, profile_dir)
                .ok_or_else(|| fail("version.dll 已被其他插件占用，请先在原管理器中还原。"))
        })
        .transpose()?
        .unwrap_or_default();
    let missing = existing.is_null()
        && disabling
        && [MODEL, PROXY]
            .iter()
            .any(|name| tracked(tx, &manifest, &initial.files[name]));
    if existing.is_null() && !any && !missing {
        ensure!(
            !advanced && !switch,
            fail("请先启用鸣潮独立加载，再应用高级设置或切换加载器版本。")
        );
        return save_off(tx, &initial, &mut manifest, config);
    }
    initial.existing(tx, root, &manifest)?;
    let (preferred, other) = if existing["capabilities"]["modFolder"] == true {
        (MOD_CONTROL, CONTROL)
    } else {
        (CONTROL, MOD_CONTROL)
    };
    let source = if initial.hashes[preferred].is_null() {
        other
    } else {
        preferred
    };
    let mut settings = read_control(&initial.files[source])?;
    let previous = &manifest["neuralRendering"];
    let preference = config["rememberNeuralModelOnly"] == true
        || (previous["mode"] == "off" && !text(&config["neuralModelId"]).is_empty());
    let frame_off = frame_mode(&settings) == "off";
    if preference
        && *nr == "off"
        && settings["dlss5"] != true
        && !missing
        && (previous["mode"] == "off"
            || (previous.is_null() && !tracked(tx, &manifest, &initial.files[MODEL])))
        && (fg.is_null() || (*fg == "off" && frame_off && !enabled(&manifest["mfg"]["mode"])))
        && !advanced
        && !switch
    {
        return save_off(tx, &initial, &mut manifest, config);
    }
    let both_off = disabling
        && (if nr.is_null() {
            settings["dlss5"] != true
        } else {
            !enabled(nr)
        })
        && (if fg.is_null() {
            frame_off
        } else {
            !enabled(fg)
        });
    ensure!(
        !missing || any || both_off,
        fail("独立加载器缺失，请重新检查当前配置。")
    );
    let selected =
        binaries::Selection::resolve(tx, &initial, config, &existing, both_off, &manifest)?;
    let layout =
        layout::Layout::plan(tx, &initial, &manifest, config, &selected.engine, &existing)?;
    initial.validate(tx)?;
    selected.install(tx, &initial, &mut manifest)?;
    profile::save(
        config,
        &mut manifest,
        &mut settings,
        &selected.model,
        both_off,
    );
    layout.apply_ui(tx, &initial, &mut manifest)?;
    if both_off && manifest["route"] == "wuwa-proxy" {
        binaries::release(
            tx,
            &initial,
            &mut manifest,
            profile_dir.unwrap_or(Path::new("")),
            settings["xemfgStandalone"] == 1,
        )?;
    }
    if manifest["mfg"].is_object() && manifest["mfgLoader"].is_object() {
        for field in ["version", "packageId", "sha256"] {
            manifest["mfg"][field] = manifest["mfgLoader"][field].clone();
        }
    }
    layout.apply_control(tx, &initial, &mut manifest, &settings)?;
    manifest["route"] = json!("wuwa-proxy");
    manifest["resourceProtection"] = json!(if initial.index.is_some() {
        "launcher-index"
    } else {
        "adjacent-only"
    });
    manifest["hardwareProfile"] = config["hardwareProfile"].clone();
    if !text(&config["resourcePreset"]).is_empty() {
        manifest["resourcePreset"] = config["resourcePreset"].clone();
    }
    tx.save_manifest(&manifest)?;
    log(json!({"code":"wuwaProxyConfigured","params":{"file":PROXY}}));
    Ok(
        json!({"ok":true,"hardwareProfile":config["hardwareProfile"],"neuralResult":manifest["neuralRendering"],"mfgResult":manifest["mfg"]}),
    )
}
