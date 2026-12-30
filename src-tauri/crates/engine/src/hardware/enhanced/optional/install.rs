//! One owner per installed file and one rollback record per edited INI field.
//! HUD overlays can share an OptiScaler host with a separate graphics route.
mod editor;
mod graphics;
mod migration;
mod monitor;
mod native;
mod plugins;
mod selection;
mod standalone;
use super::{
    super::{
        apply_neural, file, ownership,
        shared::{self, ConfigText},
    },
    *,
};
use crate::{
    library::{compatibility, details, routes, version::Version},
    review::{self, Failure, rejected},
    storage::{registration, transaction::Transaction, wuwa},
};
use anyhow::bail;
use std::collections::HashSet;

fn conflict(name: &str) -> anyhow::Error {
    rejected(
        "errGraphicsRoute",
        format!("目标已由游戏或其他插件使用：{name}"),
    )
}
fn graphics_error(e: anyhow::Error) -> anyhow::Error {
    if e.is::<Failure>() || e.is::<runtime::Missing>() || e.is::<storage::journal::JournalError>() {
        e
    } else {
        rejected("errGraphicsRoute", e.to_string())
    }
}
fn obj(value: &Value) -> Value {
    if value.is_object() {
        value.clone()
    } else {
        json!({})
    }
}
fn remove(value: &mut Value, name: &str) {
    if let Some(map) = value.as_object_mut() {
        map.shift_remove(name);
    }
}
fn is_proxy(path: &Path) -> bool {
    matches!(
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
            .as_str(),
        "version.dll"
            | "winmm.dll"
            | "dinput8.dll"
            | "dxgi.dll"
            | "d3d8.dll"
            | "d3d9.dll"
            | "d3d10.dll"
            | "d3d11.dll"
            | "d3d12.dll"
            | "ddraw.dll"
            | "opengl32.dll"
            | "dbghelp.dll"
            | "dbgcore.dll"
            | "winhttp.dll"
    )
}
fn unavailable(tx: &Transaction, path: &Path) -> Option<String> {
    review::reservation(path).or_else(|| tx.exists(path).then(|| review::occupied(path)))
}
fn target(scan: &Value, options: &Value) -> Value {
    let mut exe = if options["target"].is_object() {
        options["target"].clone()
    } else {
        obj(&scan["chosen"])
    };
    copy_keys(&mut exe, options, &["api", "apiLabel", "bitness"]);
    if let Some(path) = file(&options["exePath"]) {
        exe["path"] = json!(path);
    }
    exe
}

fn validate(root: &Path, scan: &Value, options: &Value, tx: Option<&Transaction>) -> Result<Value> {
    let route = string(&options["route"]);
    let graphics = &options["graphics"];
    let mut exe = target(scan, options);
    let path = file(&exe["path"])
        .ok_or_else(|| rejected("errNoExe", "未在游戏目录中找到可执行文件"))?
        .to_owned();
    checked(root, &relative(root, &path))?;
    exe["launcherProtected"] =
        (exe["launcherProtected"] == true || wuwa::game_root(root, &path).is_some()).into();
    if route == "sm86-delta" {
        exe["steamMiles"] = miles(&path).into();
    }
    if route == "anr-addon" {
        ensure!(
            hosts::supports_host_staged(&path, string(&exe["api"]), "FGNvngxReplacement", tx),
            "ANR 附加包需要当前游戏可加载、支持自定义帧生成提供程序的 OptiScaler。"
        );
        exe["hasAnrAddonHost"] = true.into();
    }
    if matches!(
        route,
        "xemfg" | "xemfg-optiscaler" | "optifg" | "mfg-scene-feed"
    ) {
        exe["antiCheatWarning"] = (exe["antiCheatWarning"] == true
            || compatibility::has_anti_cheat(root, Some(&path)))
        .into();
        if let Some(reason) = routes::graphics_route_reason(route, &exe) {
            bail!(reason);
        }
    }
    let supported = if route == "hud" {
        routes::supports_monitor(&exe)
    } else {
        routes::component_routes_for(&exe).contains(&route)
    };
    ensure!(
        supported,
        "所选路线与当前程序、图形 API 或帧生成输入不匹配。"
    );
    let gpu = json!({"name":options["gpuName"],"nvidiaPresent":options["nvidiaPresent"]});
    if let Some(reason) = routes::gpu_reason(route, &gpu) {
        bail!(reason);
    }
    if let Some(selection) = graphics.get("nativeRuntimes") {
        ensure!(route.starts_with("sm86"), "原生运行库选项仅适用于 sm86。");
        let selected = native::validate(selection)?;
        if let Some(kinds) = exe["sm86NativeKinds"].as_array() {
            ensure!(
                selected.iter().all(|kind| kinds.iter().any(|v| v == *kind)),
                "所选游戏程序缺少对应的原生运行库，请重新选择。"
            );
        }
    }
    if let Some(build) = graphics.get("buildId") {
        sm86_pack(route, string(build), file(&options["userDataDir"]))?;
    }
    ensure!(
        graphics.get("intelPackageId").is_none() || matches!(route, "xemfg" | "mfg-scene-feed"),
        "Intel 运行库选版仅适用于独立 XeMFG 或场景输入非 NVIDIA 路线。"
    );
    if let Some(enabled) = graphics.get("neural") {
        ensure!(
            route == "anr" && enabled.is_boolean(),
            "神经渲染选项只适用于 ANR 完整包。"
        );
        if enabled == true {
            ensure!(
                exe["hasNativeDlss"] == true,
                "ANR 联用神经渲染需要原生 DLSS 超分输入。"
            );
            ensure!(
                !crate::hardware::video::architecture(string(&gpu["name"]))["sm"].is_null(),
                "DLSS 神经渲染需要识别到兼容的 NVIDIA CUDA 显卡。ANR 补帧可单独使用。"
            );
        }
    }
    Ok(exe)
}

pub fn validate_target(root: &Path, scan: &Value, options: &Value) -> Result<Value> {
    validate(root, scan, options, None).map_err(graphics_error)
}

#[derive(Clone)]
struct Field {
    section: String,
    key: String,
    value: String,
}
fn field(section: &str, key: &str, value: impl ToString) -> Field {
    Field {
        section: section.to_owned(),
        key: key.to_owned(),
        value: value.to_string(),
    }
}

struct Install<'a> {
    tx: &'a mut Transaction,
    manifest: &'a mut Value,
    scan: &'a Value,
    options: &'a Value,
    target: &'a Value,
    exe: &'a Path,
    bin: &'a Path,
    route: &'a str,
    graphics: &'a Value,
    profile: &'a Path,
    payload: &'a Path,
    active: Value,
    previous: Value,
    overlay: bool,
    files: Value,
    settings: Vec<Value>,
    shared: Value,
}

impl Install<'_> {
    fn local(&self, name: &str) -> Result<PathBuf> {
        checked(self.bin, name)
    }
    fn owned(&self, rel: &str) -> bool {
        !string(&self.previous["files"][rel]).is_empty()
    }
    fn source(&self, pack: &Value, item: &Value) -> Result<PathBuf> {
        let source = checked(self.payload, string(&item["path"]))?;
        if !matches(&source, item) {
            return Err(Failure(json!({"ok":false,"code":"errGraphicsRoute","message":format!("请重新准备组件：{}",string(&pack["name"])),
                "dependencies":[format!("runtime:{}",string(&pack["id"]))]})).into());
        }
        Ok(source)
    }
    fn copy(&mut self, source: &Path, dest: &Path, digest: &str, replace: bool) -> Result<()> {
        let rel = self.tx.relative(dest)?;
        let before = ownership::hash(self.tx, dest)?;
        if self.route == "hud" && !self.owned(&rel) && before == digest {
            return Ok(());
        }
        if !self.owned(&rel) && !replace {
            if is_proxy(dest) {
                if let Some(reason) = unavailable(self.tx, dest) {
                    bail!("{reason} 当前方案需要 {rel}，请保留原文件并在原工具中核对。");
                }
            } else if self.tx.exists(dest) {
                return Err(conflict(&rel));
            }
        }
        if before != digest {
            self.tx.copy_tracked(
                self.manifest,
                source,
                dest,
                &json!({"kind":"addon","expectedBefore":before}),
            )?;
        }
        self.files[rel] = digest.into();
        Ok(())
    }
    fn read(&self, file: &Path) -> Result<ConfigText> {
        if !self.tx.exists(file) {
            return ConfigText::parse(file, &[]);
        }
        ensure!(
            self.tx.is_file(file)
                && self
                    .tx
                    .effective(file)
                    .is_none_or(|p| p.metadata().is_ok_and(|m| m.len() <= 4 * 1024 * 1024)),
            "配置文件无效：{}",
            file.display()
        );
        ConfigText::parse(file, &self.tx.read(file)?)
    }
    fn bits(&self) -> u32 {
        self.target["bitness"].as_u64().unwrap_or_default() as u32
    }
    fn api(&self) -> &str {
        string(&self.target["api"])
    }
    fn register(&mut self) -> Result<()> {
        self.manifest["vulkanLayer"] = registration::vulkan::register(
            self.tx,
            &self.payload.join("reshade-vulkan"),
            self.profile,
            self.bits(),
            false,
        )?;
        Ok(())
    }
    fn run(&mut self) -> Result<Value> {
        let mut neural = false;
        match self.route {
            "hud" => self.monitor()?,
            "xemfg" | "mfg-scene-feed" => return self.standalone(),
            "optifg" => self.opti_fg()?,
            "xemfg-optiscaler" => self.xe_opti()?,
            _ => neural = self.graphics()?,
        }
        let key = if self.overlay {
            "performanceMonitor"
        } else {
            "graphicsRoute"
        };
        if self.overlay || !self.manifest[key].is_object() {
            self.manifest[key] = json!({});
        }
        self.manifest[key]["files"] = self.files.take();
        self.manifest[key]["settings"] = Value::Array(std::mem::take(&mut self.settings));
        self.manifest[key]["shared"] = self.shared.take();
        self.tx.save_manifest(self.manifest)?;
        if neural {
            let mut options = json!({"mode":if self.graphics["neural"]==true{"latest_compatible"}else{"off"},
                "modelId":self.options["neuralModelId"],"expectedSha256":self.options["neuralModelSha256"],"exePath":self.exe});
            copy_keys(
                &mut options,
                self.options,
                &[
                    "apiOverride",
                    "payloadDir",
                    "userDataDir",
                    "resources",
                    "gpuName",
                    "hardwareProfile",
                    "runtimeStack",
                ],
            );
            apply_neural(self.tx, self.scan, self.manifest, &options, &mut |_| {})?;
            self.manifest["graphicsRoute"]["neural"] = self.graphics["neural"].clone();
            self.tx.save_manifest(self.manifest)?;
        }
        Ok(self.manifest.clone())
    }
}

pub fn install_optional(
    tx: &mut Transaction,
    scan: &Value,
    manifest: &mut Value,
    options: &Value,
    _log: &mut dyn FnMut(Value),
) -> Result<Value> {
    let target = validate(tx.root(), scan, options, Some(tx)).map_err(graphics_error)?;
    let exe = Path::new(string(&target["path"]));
    let bin = exe
        .parent()
        .ok_or_else(|| rejected("errNoExe", "未在游戏目录中找到可执行文件"))?;
    let api = string(&target["api"]);
    let route = string(&options["route"]);
    let active = match options.get("activeManifest") {
        Some(v) => v.clone(),
        None => tx.active_manifest()?.unwrap_or_default(),
    };
    let standalone = matches!(route, "xemfg" | "mfg-scene-feed");
    if !manifest.is_object() {
        *manifest = tx.begin_manifest(exe, api, standalone)?;
    }
    if standalone {
        if let Some(previous) = manifest["route"]
            .as_str()
            .filter(|v| !v.is_empty() && *v != route)
        {
            return Err(conflict(previous));
        }
        if let Some(previous) = manifest["game"]["exe"].as_str().filter(|v| !v.is_empty())
            && !same(previous, &tx.relative(exe)?)
        {
            return Err(rejected(
                "errPreviewChanged",
                "请先在安装方式中切换到所选游戏程序，再修改图形参数。",
            ));
        }
    }
    let overlay = route == "hud" && active.is_object() && active["route"] != "hud";
    let previous = if overlay {
        manifest["performanceMonitor"].clone()
    } else if manifest["route"] == route {
        manifest["graphicsRoute"].clone()
    } else {
        Value::Null
    };
    if previous.is_object() || manifest["performanceMonitor"].is_object() {
        shared::check_owned(tx, manifest).map_err(graphics_error)?;
    }
    if overlay {
        manifest["game"] = active["game"].clone();
    } else {
        manifest["route"] = route.into();
    }
    copy_keys(&mut manifest["game"], &target, &["bitness", "apiLabel"]);
    let payload = file(&options["payloadDir"]).unwrap_or_else(|| Path::new(""));
    let profile = file(&options["userDataDir"]).unwrap_or_else(|| Path::new(""));
    let settings = if options["monitorSettingsOnly"] == true {
        items(&previous["settings"]).to_vec()
    } else {
        vec![]
    };
    let mut install = Install {
        tx,
        manifest,
        scan,
        options,
        target: &target,
        exe,
        bin,
        route,
        graphics: &options["graphics"],
        profile,
        payload,
        active,
        overlay,
        files: obj(&previous["files"]),
        settings,
        shared: obj(&previous["shared"]),
        previous,
    };
    install.run().map_err(graphics_error)
}
