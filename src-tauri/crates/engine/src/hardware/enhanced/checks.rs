//! Facts for the combined diagnostics panel. Files establish configuration,
//! never whether a frame was rendered or a plugin executed in the last run.
use super::{
    addon_layer, file, ini, items, neural, relative, same, select_safe_reshade_hook, string,
};
use crate::{
    hardware::policy,
    library::{details, version::Version},
    pe::Pe,
    storage::{self, restore, transaction::original_path},
};
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn for_target<'a>(root: &Path, scan: &Value, record: &'a Value) -> &'a Value {
    let exe = file(&scan["chosen"]["path"]);
    let path = &record["game"]["exe"];
    if exe.is_some()
        && (neural::target_matches(root, exe, path)
            || (file(path).is_none() && items(&scan["exeCandidates"]).len() == 1))
    {
        record
    } else {
        &Value::Null
    }
}

fn backup(root: &Path, scan: &Value, manifest: &Value) -> Result<Value> {
    let pending =
        restore::has_pending_recovery(root) || !string(&manifest["restorePhase"]).is_empty();
    let archive = if manifest.is_null() && !pending && scan["hasBackup"] == true {
        restore::recoverable_manifest(root)?.map(|v| v["manifest"].clone())
    } else {
        None
    };
    let record = archive.as_ref().unwrap_or(manifest);
    let replaced = items(&record["replaced"]);
    let intact = replaced.iter().all(|row| {
        original_path(root, record, string(&row["rel"])).is_ok_and(|path| {
            path.symlink_metadata()
                .is_ok_and(|m| m.is_file() && !storage::is_redirect(&m))
        })
    });
    let added = items(&record["added"]).len();
    let (badge, message) = if pending {
        (
            "有中断的操作待恢复",
            "关闭游戏后可从事务记录恢复文件。".into(),
        )
    } else if !intact {
        (
            "备份异常",
            "缺少原始备份文件，请检查游戏目录中的 _DLSS5_Backup。".into(),
        )
    } else if archive.is_some() {
        (
            "可从历史备份恢复",
            "发现与历史清单匹配的残留组件，可预览将恢复的文件。".into(),
        )
    } else if manifest.is_object() {
        (
            "已记录部署",
            format!(
                "已记录 {} 个替换文件与 {added} 个新增文件。还原前会核对备份和目标文件。",
                replaced.len()
            ),
        )
    } else {
        (
            "无 NeuralFrame 部署记录",
            "未找到 NeuralFrame 部署记录；这不代表游戏目录没有其他工具或用户的修改。".into(),
        )
    };
    Ok(
        json!({"ok":intact&&!pending,"hasManifest":record.is_object(),"replacedCount":replaced.len(),
        "addedCount":added,"pendingJournal":pending,"backupFilesIntact":intact,"badge":badge,"message":message}),
    )
}

pub(super) fn exports(path: &Path, names: &[&str], module: Option<&str>) -> bool {
    Pe::open(path).ok().flatten().is_some_and(|mut pe| {
        pe.has_exports(
            &names.iter().map(|&s| s.to_owned()).collect::<Vec<_>>(),
            module,
        )
    })
}

fn streamline<'a>(scan: &'a Value, name: &str) -> Option<&'a Value> {
    let symbols: &[&str] = if name == "sl.interposer.dll" {
        &["slInit", "slShutdown", "slGetFeatureFunction"]
    } else {
        &["slGetPluginFunction"]
    };
    items(&scan["streamlineFiles"]).iter().find(|f| {
        string(&f["name"]).eq_ignore_ascii_case(name)
            && f["featureMismatch"] != true
            && f["bitness"] == scan["chosen"]["bitness"]
            && file(&f["path"]).is_some_and(|p| exports(p, symbols, Some(name)))
    })
}

fn private_reflex(dir: &Path) -> Option<Value> {
    let text = ini::read(&dir.join("OptiScaler.ini"));
    let root = ini::get(&text, "Libraries", "OptiDllPath")
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        .unwrap_or("OptiScaler");
    let path = std::path::absolute(dir.join(root).join(r"streamline\sl.reflex.dll")).ok()?;
    let rel = path.strip_prefix(dir).ok()?.to_str()?;
    let path = storage::checked_child(dir, rel).ok()?;
    let mut pe = Pe::open(&path).ok().flatten()?;
    if pe.bitness(true, false) != Some(64)
        || !pe.has_exports(&["slGetPluginFunction".into()], Some("sl.reflex.dll"))
    {
        return None;
    }
    Some(json!({"version":Version::read(&mut pe).number()}))
}

fn reflex(scan: &Value, dir: &Path, asi: bool, mfg: &Value) -> Value {
    let private = asi.then(|| private_reflex(dir)).flatten();
    let found = private
        .as_ref()
        .or_else(|| streamline(scan, "sl.reflex.dll"));
    let message = if found.is_some() {
        "已检测到 Reflex DLL，是否执行需在游戏中验证。"
    } else {
        "未检测到独立 Reflex DLL，无法据此判断延迟控制是否生效。"
    };
    json!({"ok":found.is_some(),"hasReflexDll":found.is_some(),
        "reflexVersion":found.and_then(|r|r["version"].as_str().filter(|s|!s.is_empty())),
        "hardwareFlipMetering":mfg["gpuSupport"]["hardwareFlipMetering"]==true,"message":message})
}

fn dlss(
    root: &Path,
    scan: &Value,
    manifest: &Value,
    active: &Value,
    hook: &Value,
    protected: bool,
) -> Value {
    let exe = &scan["chosen"];
    let original = |f: &Value| {
        f["bitness"].as_u64().is_some_and(|n| n > 0)
            && f["bitness"] == exe["bitness"]
            && f["featureMismatch"] != true
            && file(&f["path"]).is_some_and(|p| {
                !items(&manifest["added"])
                    .iter()
                    .any(|added| same(string(added), &relative(root, p)))
            })
    };
    let native = items(&scan["dlssFiles"])
        .iter()
        .filter(|f| {
            original(f)
                && string(&f["name"]).eq_ignore_ascii_case("nvngx_dlss.dll")
                && file(&f["path"]).is_some_and(|path| {
                    ["D3D12", "VULKAN", "D3D11"].iter().any(|api| {
                        exports(
                            path,
                            &[&format!("NVSDK_NGX_{api}_EvaluateFeature")],
                            Some("nvngx_dlss.dll"),
                        )
                    })
                })
        })
        .collect::<Vec<_>>();
    let replaced = items(&active["replaced"])
        .iter()
        .filter(|r| {
            native
                .iter()
                .any(|f| neural::target_matches(root, file(&f["path"]), &r["rel"]))
        })
        .collect::<Vec<_>>();
    let (mut mode, mut summary) = if let Some(row) = replaced.first() {
        let version = |key: &str| {
            row[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("未知版本")
        };
        (
            "upgraded_from_low",
            format!(
                "部署记录包含 {} 处 DLSS 文件替换（{} → {}）；实际加载版本请查看运行诊断。",
                replaced.len(),
                version("oldVersion"),
                version("newVersion")
            ),
        )
    } else if !native.is_empty()
        && native
            .iter()
            .all(|f| string(&f["version"]).trim().starts_with("1."))
    {
        (
            "dlss1x_feeder",
            format!(
                "检测到 DLSS 1.x ({})，需要通过 Feeder 路线提供神经渲染输入；请先预览安装。",
                string(&native[0]["version"])
            ),
        )
    } else if native.is_empty() {
        let count = items(&scan["upscalerFiles"])
            .iter()
            .filter(|f| {
                original(f)
                    && ((exe["apiLabel"] == "DirectX 12"
                        && (f["optiFgDx12Input"] == true || f["xeMfgDx12Input"] == true))
                        || (exe["api"] == "vulkan" && f["xeMfgVkInput"] == true)
                        || (exe["apiLabel"] == "DirectX 11"
                            && matches!(
                                string(&f["name"]).to_ascii_lowercase().as_str(),
                                "libxess.dll" | "libxess_dx11.dll"
                            )
                            && file(&f["path"]).is_some_and(|p| {
                                exports(p, &["xessD3D11Execute", "xessGetVersion"], None)
                            })))
            })
            .count();
        (
            "no_dlss_feeder",
            if count > 0 {
                format!(
                    "未检测到游戏原有 DLSS 文件（检测到 {count} 个 FSR/XeSS 组件），可评估 Feeder 或 OptiScaler 路线；神经渲染与帧生成的支持条件分别检查。"
                )
            } else {
                "未检测到游戏原有 DLSS 文件，可评估 Feeder 神经渲染路线；这不代表游戏支持帧生成解锁。".into()
            },
        )
    } else if let Some(old) = native.iter().find(|f| {
        let version = string(&f["version"]).trim();
        version.starts_with("2.") || version.starts_with("3.")
    }) {
        (
            "low_dlss_ready",
            format!(
                "检测到游戏原有 DLSS {}（{}），可预览组件更新并保留原文件备份；运行库更新不等于启用神经渲染。",
                string(&old["version"]),
                old["rel"].as_str().unwrap_or("undefined")
            ),
        )
    } else {
        (
            "native_ready",
            "已检测到游戏原有 DLSS 文件，可预览兼容的组件更新；文件存在不代表神经渲染已经生效。"
                .into(),
        )
    };
    if active["route"] == "feeder" && matches!(mode, "dlss1x_feeder" | "no_dlss_feeder") {
        summary =
            "已记录 Feeder 安装路线；实际模型、工作分辨率和加载情况请查看游戏配置与运行诊断。"
                .into();
    }
    if protected {
        mode = "wuwa-proxy";
        summary =
            "鸣潮保留启动器校验的 DLSS 文件。神经渲染与补帧使用主程序旁的 version.dll。".into();
    } else if let Some(issue) = hook["issue"].as_str() {
        summary.push(' ');
        summary.push_str(issue);
    } else if let Some(conflict) = hook["avoidedConflict"].as_str() {
        summary.push_str(&format!(
            " 检测到 {conflict} 被其他组件占用，安装预览将评估 {} 备用入口。",
            string(&hook["hook"])
        ));
    }
    let mut result = json!({"mode":mode,"summary":summary});
    if protected {
        result["hook"] = "version.dll".into();
        result["avoidedConflict"] = Value::Null;
    } else {
        for key in ["hook", "avoidedConflict"] {
            if let Some(value) = hook.get(key) {
                result[key] = value.clone();
            }
        }
    }
    result
}

pub(super) struct Checks<'a> {
    pub scan: &'a Value,
    pub neural: &'a Value,
    pub mfg: &'a Value,
    pub hardware: &'a Value,
    pub profile: &'a str,
    pub tier: Option<&'a str>,
    pub protected: bool,
}

impl Checks<'_> {
    pub fn evaluate(&self, root: &Path, manifest: &Value) -> Result<Value> {
        let Self {
            scan,
            neural,
            mfg,
            hardware,
            profile,
            tier,
            protected,
        } = *self;
        let exe = &scan["chosen"];
        let dir = file(&exe["path"]).and_then(Path::parent).unwrap_or(root);
        let active = for_target(root, scan, manifest);
        let config = &mfg["currentConfig"];
        let backend = string(&config["backend"]);
        let classic = matches!(backend, "renodx-mfgunlock" | "mfg-unlocker-asi");
        let mode = string(&config["mode"]);
        let conflicts = items(&mfg["conflicts"]);
        let mfg_active = config["installed"] == true
            && !matches!(mode, "" | "off" | "unknown")
            && (!classic
                || (config["recognizedBuild"] == true
                    && !conflicts
                        .iter()
                        .any(|item| item["code"] == "MFG_CONFIGURATION_UNVERIFIED")));
        let neural_active =
            neural["installed"] == true && !matches!(string(&neural["mode"]), "" | "off");
        let mut conflicts = conflicts
            .iter()
            .filter(|c| {
                mfg_active
                    || !matches!(
                        string(&c["code"]),
                        "UNSUPPORTED_API_FOR_MFG" | "UNSUPPORTED_BITNESS_FOR_MFG"
                    )
            })
            .cloned()
            .collect::<Vec<_>>();
        let ini = ini::read(&dir.join("ReShade.ini"));
        let enabled = |name: &str| ini::enable_addons(&ini, &[name]) == ini;
        let classic_dx12 = !protected
            && exe["bitness"] == 64
            && exe["api"] == "dxgi"
            && exe["apiLabel"] == "DirectX 12"
            && (matches!(string(&active["route"]), "native" | "renodx")
                || (string(&active["route"]).is_empty()
                    && (exe["hasNativeDlss"] == true || exe["hasNativeDlssFg"] == true)));
        let proxy = if exe.is_object() && exe["api"] != "vulkan" && (classic_dx12 || classic) {
            details::addon_proxy(exe, "dxgi")
        } else {
            Value::Null
        };
        let host = !protected
            && if exe["api"] == "vulkan" {
                file(&active["vulkanLayer"]["manifest"]).is_some_and(|p| {
                    addon_layer(
                        p,
                        exe["bitness"].as_u64().unwrap_or_default() as u32,
                        None,
                        None,
                    )
                })
            } else {
                proxy["installed"] == true && proxy["issue"].is_null()
            };
        let names = items(&neural["dependencies"]["consumerAddons"])
            .iter()
            .filter_map(Value::as_str)
            .filter(|name| neural::RENDERERS.contains(name))
            .collect::<Vec<_>>();
        let uses_nr = !names.is_empty() && neural["dependencies"]["optiInstalled"] != true;
        let has_nr = neural_active && uses_nr && host && names.into_iter().any(enabled);
        let has_mfg = mfg_active
            && backend == "renodx-mfgunlock"
            && host
            && enabled("renodx-mfgunlock.addon64");
        let asi = mfg_active && backend == "mfg-unlocker-asi" && !protected;
        let configured_nr = neural_active && (!(uses_nr && (classic_dx12 || classic)) || has_nr);
        let configured_mfg = if classic { has_mfg || asi } else { mfg_active };
        let both = configured_nr && configured_mfg;
        if has_nr && asi {
            conflicts.push(json!({"severity":"warning","file":"MFGUnlocker.asi","code":"MIXED_BACKEND_HOOKS",
            "message":"检测到 ReShade 神经渲染插件与 OptiScaler ASI 版 MFG 插件混用，建议统一使用 ReShade 插件版 renodx-mfgunlock.addon64。"}));
        }
        let read = |key: &str| {
            ini::get(&ini, "RenoDX.MFGUnlock", key)
                .filter(|s| !s.is_empty())
                .unwrap_or("0")
        };
        let runtime = read("RuntimeSelectionMode");
        let pair = both && has_nr && has_mfg;
        let ok = (!pair || runtime == "1")
            && (mode == "off"
                || asi
                || mfg["dlssg"]["valid"] == true
                || streamline(scan, "sl.interposer.dll").is_some()
                || streamline(scan, "sl.dlss_g.dll").is_some());
        let message = if protected {
            "保留游戏原生 Streamline；独立加载器在运行时接入，是否成功请看本次进程的遥测。"
        } else if !pair {
            "未检测到需要检查的 ReShade 双插件组合；此处不判断运行时 NGX 上下文是否冲突。"
        } else if runtime == "1" {
            "已配置 RuntimeSelectionMode=1，实际 Streamline / NGX 绑定是否成功需查看本次游戏运行诊断。"
        } else {
            "注意：RenoDX DLSS 5 与 MFGUnlock 同时存在时建议将 RuntimeSelectionMode 设为 1，以防止 NGX 上下文绑定错位。"
        };
        let mut chain = json!({"ok":ok,"message":message});
        let bam = read("BoundaryArtifactMitigationMode");
        let mitigation = has_mfg && matches!(bam, "1" | "2");
        let message = if !has_mfg {
            "当前加载路线不提供 RenoDX 边界伪影缓解配置；运动矢量和插帧质量需在游戏中确认。".into()
        } else if mitigation {
            format!("已配置边界伪影缓解模式 {bam}；实际插帧质量需在游戏中确认。")
        } else {
            "未检测到边界伪影缓解配置。".into()
        };
        let mut motion = json!({"configurationSupported":has_mfg,"mitigationActive":mitigation,"message":message});
        let guard = read("QualityGuardMode");
        let hdr = mfg["knownGame"]["hdrFix"] == true;
        let message = if protected {
            "使用游戏原生输入；未配置 RenoDX QualityGuard，HUD 与 HDR 表现需要在游戏中验证。".into()
        } else if !has_mfg {
            "当前加载路线未配置 RenoDX QualityGuard。".into()
        } else if hdr {
            format!(
                "该游戏在 HDR 下有 UI 保护建议；当前 QualityGuardMode={guard}，实际效果需在游戏中确认。"
            )
        } else {
            "按现有配置检查 HUD 输入策略，无法从磁盘文件确认画面稳定性。".into()
        };
        let mut hud = json!({"configurationSupported":has_mfg,"hdrGameNeedsGuard":has_mfg&&hdr&&guard!="2","message":message});
        if has_mfg {
            chain["runtimeSelectionMode"] = runtime.into();
            motion["ok"] = mitigation.into();
            hud["ok"] = (!hdr || guard == "2").into();
            hud["qualityGuardMode"] = guard.into();
        }
        let budget = policy::evaluate(
            "budget",
            &json!({"neuralMode":if configured_nr{string(&neural["mode"])}else{"off"},
            "mfgMode":if configured_mfg{mode}else{"off"},"vramTotalMB":hardware["gpu"]["vramTotalMB"],"hardwareProfile":profile,"resourceTier":tier}),
        );
        let safe = if classic_dx12 {
            proxy
        } else {
            select_safe_reshade_hook(
                dir,
                exe["api"].as_str().unwrap_or("dxgi"),
                string(&exe["apiLabel"]),
                "dxgi",
                None,
            )?
        };
        Ok(
            json!({"bothActive":both,"dllConflicts":conflicts,"slChainCheck":chain,"motionVectorCheck":motion,"hudFlickerCheck":hud,
            "vramBudget":budget,"reflexCheck":reflex(scan,dir,asi,mfg),"backupCheck":backup(root,scan,manifest)?,
            "dlssCompat":dlss(root,scan,manifest,active,&safe,protected)}),
        )
    }
}
