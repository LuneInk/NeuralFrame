//! Encore is installed as one versioned group. User-provided matching
//! runtimes can be reused, but are never added to the removal ledger.
use super::*;
mod sources;
#[cfg(test)]
mod tests;
use crate::{
    library::version::Version,
    review,
    storage::{restore::check_encore_files, transaction::set_installed_hash},
};
use chrono::{SecondsFormat, Utc};
pub use sources::existing_sr;
use std::collections::{HashMap, HashSet};

fn rows(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn enabled(value: &Value) -> bool {
    !matches!(text(value), "" | "off")
}
pub fn assert_model_version(version: &str) -> Result<()> {
    ensure!(
        matches!(version, "310.8.0" | "310.8.0.0" | "310.9.16" | "310.9.16.0"),
        fail("当前 Encore 适配支持 310.8.0 / 310.9.16 神经模型。")
    );
    Ok(())
}
pub fn selected(settings: &Value) -> Result<Vec<&'static str>> {
    let kinds = ["fg", "sr", "nr"];
    let selected = if let Some(value) = settings.get("runtimeFiles") {
        let files = rows(value);
        let selected = kinds
            .into_iter()
            .filter(|name| files.iter().any(|v| v == *name))
            .collect::<Vec<_>>();
        ensure!(
            value.is_array() && files.len() == selected.len(),
            fail("Encore 配套运行库选择无效。")
        );
        selected
    } else {
        let spatial = config::spatial(settings)
            && settings["mfgMode"] == "off"
            && settings["neuralMode"] == "off";
        kinds
            .into_iter()
            .filter(|kind| match *kind {
                "fg" => !spatial,
                "sr" => settings["upscaling"] == "dlss",
                _ => enabled(&settings["neuralMode"]),
            })
            .collect()
    };
    if enabled(&settings["mfgMode"]) && !selected.contains(&"fg")
        || settings["upscaling"] == "dlss" && !selected.contains(&"sr")
        || enabled(&settings["neuralMode"]) && !selected.contains(&"nr")
    {
        return Err(fail("当前 Encore 功能缺少对应的配套运行库，请调整选择。"));
    }
    Ok(selected)
}
pub fn assert_target(root: &Path, scan: &Value, selected: &Value, gpu: &Value) -> Result<Value> {
    let target = chosen(scan, Some(selected));
    if wuwa::game_root(root, Path::new(text(&target["path"]))).is_some() {
        return Err(fail("鸣潮继续使用独立加载路线，不切换 Encore。"));
    }
    if let Some(issue) =
        target_issue(root, &target).or_else(|| routes::gpu_reason("encore", &json!({"name":gpu})))
    {
        return Err(fail(issue));
    }
    Ok(target)
}

type Owned = HashMap<String, (String, String)>;
fn ownership(tx: &Transaction, previous: &Value) -> Result<Owned> {
    let mut known = HashMap::new();
    for (rel, hash) in previous["encore"]["files"]
        .as_object()
        .into_iter()
        .flatten()
    {
        let path = tx.safe(rel)?;
        known.insert(key(&path), (rel.clone(), text(hash).to_owned()));
    }
    Ok(known)
}

fn checked_before(tx: &Transaction, file: &Path, owned: &Owned) -> Result<Value> {
    if !tx.exists(file) {
        return Ok(Value::Null);
    }
    let record = owned.get(&key(file));
    let digest = tx.digest(file)?;
    if !record
        .is_some_and(|(_, hash)| *hash == digest || file.file_name().is_some_and(|n| n == CONFIG))
    {
        return Err(fail(format!(
            "Encore 不覆盖来源未知或已被修改的文件：{}。请先在原工具中还原。",
            tx.relative(file)?
        )));
    }
    Ok(json!(digest))
}

fn choose_proxy(tx: &mut Transaction, bin: &Path, previous: &Value) -> Result<String> {
    if let Some(name) = previous["encore"]["proxy"]
        .as_str()
        .filter(|s| !s.is_empty())
    {
        ensure!(PROXIES.contains(&name), fail("Encore 加载器记录无效。"));
        return Ok(name.to_owned());
    }
    let mut reserved = Vec::new();
    for name in PROXIES {
        let path = child(bin, name)?;
        if let Some(reason) =
            review::reservation(&path).or_else(|| tx.exists(&path).then(|| review::occupied(&path)))
        {
            reserved.push(reason);
            continue;
        }
        if !reserved.is_empty() {
            for reason in reserved {
                tx.notice(reason);
            }
            tx.notice(format!("保留现有入口，Encore 将使用 {name}。"));
        }
        return Ok(name.to_owned());
    }
    Err(fail(format!(
        "Encore 可用加载文件均被占用，请保留现有插件。 {}",
        reserved.join(" ")
    )))
}

fn conflicts(tx: &Transaction, bin: &Path, owned: &Owned) -> Result<()> {
    for dir in [bin.to_owned(), bin.join("plugins"), bin.join("scripts")] {
        if !tx.exists(&dir) {
            continue;
        }
        tx.relative(&dir.join(".encore-conflict-check"))?;
        for file in tx.read_dir(&dir)? {
            let rel = tx.relative(&file)?;
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let lower = name.to_ascii_lowercase();
            if dir == bin
                && matches!(
                    lower.as_str(),
                    "rtxmfg-universal.json" | "optiscaler.ini" | "dlss5-feed.cfg"
                )
            {
                return Err(fail(format!(
                    "发现其他渲染后端的配置，请先在原工具中还原：{name}"
                )));
            }
            if ![".dll", ".asi", ".addon64"]
                .iter()
                .any(|suffix| lower.ends_with(suffix))
                || owned.contains_key(&key(&file))
                || !tx.is_file(&file)
            {
                continue;
            }
            if [
                "rtx-encore",
                "rtx-unlocker",
                "dlssg-transfusion",
                "mfgunlocker",
                "renodx-mfgunlock",
                "renodx-dlss",
                "dlss5-feed",
            ]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
                || tx
                    .effective(&file)
                    .is_some_and(|path| Version::open(&path).mentions("RTX Encore"))
            {
                return Err(fail(format!(
                    "发现其他工具的渲染或补帧加载器，请先在原工具中还原：{rel}"
                )));
            }
        }
    }
    Ok(())
}

fn release_unused(
    tx: &mut Transaction,
    manifest: &mut Value,
    bin: &Path,
    items: &[sources::Item],
    known: &Owned,
    files: &mut Value,
) -> Result<()> {
    let keep = items
        .iter()
        .map(|v| key(&bin.join(&v.name)))
        .collect::<HashSet<_>>();
    for name in sources::optional() {
        let file = child(bin, name)?;
        if keep.contains(&key(&file)) {
            continue;
        }
        let Some((rel, hash)) = known.get(&key(&file)) else {
            continue;
        };
        ensure!(
            rows(&manifest["added"]).iter().any(|v| v == rel)
                && (!tx.exists(&file) || tx.digest(&file)? == *hash),
            fail(format!("Encore 配套文件已变化，请重新检查：{rel}"))
        );
        if tx.exists(&file) {
            tx.purpose(&file, "optional");
            tx.guarded_remove(&file, &json!(hash))?;
        }
        manifest["added"]
            .as_array_mut()
            .ok_or(JournalError::Invalid)?
            .retain(|v| v != rel);
        files
            .as_object_mut()
            .ok_or(JournalError::Invalid)?
            .shift_remove(rel);
        set_installed_hash(manifest, rel, None);
    }
    Ok(())
}

fn check_switch(settings: &Value, prior: &Value, engine: &sources::Engine) -> Result<()> {
    if engine.binary.is_none() || prior["verified"] != true {
        return Ok(());
    }
    let caps = &engine.meta["capabilities"];
    if settings["neuralMode"] != "off"
        && prior["capabilities"]["nrPassPlacement"] == true
        && caps["nrPassPlacement"] != true
        && config::PASS
            .iter()
            .any(|name| settings.get(*name).is_some_and(|v| v != "inherit"))
    {
        return Err(fail(
            "所选 Encore 版本不支持当前逐遍处理位置。请保留当前版本，或先将逐遍位置改为继承全局。",
        ));
    }
    if settings["dlssRenderScale"] == "custom"
        && let Some(min) = caps["dlssCustomScaleMin"].as_u64()
        && settings["dlssCustomScale"]
            .as_u64()
            .is_some_and(|v| v < min)
    {
        return Err(fail(format!(
            "所选 Encore 版本的 DLSS 自定义渲染比例最低为 {min}%，请先调整比例。"
        )));
    }
    Ok(())
}

pub fn install(
    tx: &mut Transaction,
    scan: &Value,
    options: &Value,
    log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let settings = &options["encoreSettings"];
    let selected_files = selected(settings)?;
    let api = text(&options["api"]);
    let exe = Path::new(text(&options["exePath"]));
    let bin = exe.parent().ok_or(JournalError::Unsafe)?;
    let mut target = rows(&scan["exeCandidates"])
        .iter()
        .find(|e| key(Path::new(text(&e["path"]))) == key(exe))
        .cloned()
        .ok_or_else(|| fail("Encore 目标程序已不在扫描列表中。"))?;
    target["api"] = json!(api);
    if options["apiLabel"].is_string() {
        target["apiLabel"] = options["apiLabel"].clone();
    }
    let target = assert_target(tx.root(), scan, &target, &options["gpuName"])?;
    let old = tx.active_manifest()?.unwrap_or_default();
    let same = old["route"] == "encore"
        && old["game"]["api"] == api
        && key(&tx.safe(text(&old["game"]["exe"]))?) == key(exe);
    let previous = if same { &old } else { &Value::Null };
    let retain = same && options.get("encorePackageId").is_none();
    if retain {
        check_encore_files(tx, previous)?;
    }
    let prior = installed_engine(
        tx.root(),
        previous,
        options["userDataDir"].as_str().map(Path::new),
    );
    let engine = sources::Engine::resolve(options, prior.as_ref(), retain)?;
    let owned = ownership(tx, previous)?;
    let proxy = choose_proxy(tx, bin, previous)?;
    conflicts(tx, bin, &owned)?;
    let notice = child(bin, sources::NOTICE)?;
    let mut items = engine.items(
        tx,
        options,
        &proxy,
        &selected_files,
        owned.contains_key(&key(&notice)) && tx.exists(&notice),
    )?;
    let mut reused = json!({});
    let mut before = HashMap::new();
    for item in &mut items {
        let file = child(bin, &item.name)?;
        let rel = tx.relative(&file)?;
        if sources::optional().any(|v| v == item.name)
            && !owned.contains_key(&key(&file))
            && tx.exists(&file)
            && tx.digest(&file)? == item.digest
        {
            item.reused = true;
            reused[rel] = json!(item.digest);
        } else {
            before.insert(item.name.clone(), checked_before(tx, &file, &owned)?);
        }
    }
    let file = child(bin, CONFIG)?;
    let expected = checked_before(tx, &file, &owned)?;
    let config_rel = tx.relative(&file)?;
    let input = if tx.exists(&file) {
        if let Some(path) = tx.effective(&file) {
            ensure!(
                path.metadata()?.len() <= document::MAX_BYTES as u64,
                fail("Encore 配置超过读取上限。")
            );
        }
        String::from_utf8(tx.read(&file)?)?
    } else {
        options["profile"][&config_rel].as_str().filter(|s|!s.is_empty()).unwrap_or("{\n  // RTX Encore settings managed by NeuralFrame. Other fields are preserved.\n}\n").to_owned()
    };
    let native = target["hasNativeDlss"]
        .as_bool()
        .unwrap_or_else(|| routes::native_dlss_present(scan));
    let prior_meta = prior.as_ref().map(|p| &p.0).unwrap_or(&Value::Null);
    check_switch(settings, prior_meta, &engine)?;
    let info = &engine.meta;
    let configured = config::configure(
        &input,
        settings,
        native,
        &info["capabilities"],
        prior.is_some() && prior_meta["version"] != info["version"],
    )?;
    let mut manifest = tx.begin_manifest(exe, api, false)?;
    manifest["route"] = json!("encore");
    let mut files = if same {
        previous["encore"]["files"].clone()
    } else {
        json!({})
    };
    if settings.get("runtimeFiles").is_some() {
        release_unused(tx, &mut manifest, bin, &items, &owned, &mut files)?;
    }
    for item in items {
        let dest = child(bin, &item.name)?;
        let optional = sources::optional().any(|v| v == item.name);
        tx.purpose(
            &dest,
            if item.reused {
                "reuse"
            } else if optional {
                "optional"
            } else {
                "required"
            },
        );
        if item.reused
            || item
                .source
                .as_ref()
                .is_some_and(|src| key(src) == key(&dest))
        {
            continue;
        }
        let mut meta = json!({"kind":"runtime","expectedBefore":before[&item.name]});
        if item.name == proxy {
            meta["kind"] = json!("proxy");
            meta["newVersion"] = info["version"].clone();
        }
        if let Some(source) = item.source {
            tx.copy_tracked(&mut manifest, &source, &dest, &meta)?;
        } else {
            tx.write_tracked(&mut manifest, &dest, sources::LEGACY_NOTICE, &meta)?;
        }
        ensure!(
            tx.digest(&dest)? == item.digest,
            fail(format!("Encore 配套文件与预览不一致：{}", item.name))
        );
        files[tx.relative(&dest)?] = json!(item.digest);
    }
    tx.purpose(&file, "required");
    tx.write_tracked(
        &mut manifest,
        &file,
        configured.as_bytes(),
        &json!({"kind":"config","expectedBefore":expected}),
    )?;
    files[config_rel] = json!(tx.digest(&file)?);
    let mut receipt = json!({"version":info["version"],"packageId":info["packageId"],"reusedFiles":reused,
        "recommended":info["recommended"]==true,"capabilities":info["capabilities"],"proxy":proxy,"files":files,
        "updatedAt":Utc::now().to_rfc3339_opts(SecondsFormat::Millis,true)});
    if settings.get("runtimeFiles").is_some() {
        receipt["runtimeFiles"] = json!(selected_files);
    }
    manifest["encore"] = receipt;
    manifest["neuralRendering"]["mode"] = settings["neuralMode"].clone();
    if options["model"].is_object() {
        let model = &options["model"];
        manifest["neuralRendering"]["modelId"] =
            model.get("modelId").unwrap_or(&model["id"]).clone();
        manifest["neuralRendering"]["sha256"] = model["sha256"].clone();
        manifest["neuralRendering"]["modelVersion"] = model["version"].clone();
    }
    let count = text(&settings["mfgMode"])
        .strip_prefix('x')
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1);
    manifest["mfg"] = json!({"backend":"encore","mode":settings["mfgMode"],"multiplier":count});
    tx.save_manifest(&manifest)?;
    log(json!({"code":"encoreConfigured","params":{"version":info["version"],"file":proxy}}));
    Ok(manifest)
}
