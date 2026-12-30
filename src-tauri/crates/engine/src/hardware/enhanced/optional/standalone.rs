//! XeMFG and scene-feed installations share a native MFG control file.
use super::*;
use crate::hardware::enhanced::control::{self, CONTROL, MOD_CONTROL};
const PROXY: &str = "version.dll";
const XESS_FOLDER: &str = "RTXMFG-XeSS";

fn state(value: &Value, xe: bool, allow_off: bool) -> Value {
    let count = value["multiplier"].as_f64().unwrap_or_default() as u32;
    let follow = value["followGame"] == true;
    if !xe {
        let dynamic = value["mode"] == "dynamic";
        return json!({"multiplier":(!follow).then_some(count),"dynamic":dynamic,"enabled":follow||count>=2||dynamic});
    }
    if allow_off && value["xemfgFrames"].as_f64() == Some(1.0) {
        return json!({"multiplier":null,"dynamic":false,"enabled":false});
    }
    let frames = value["xemfgFrames"]
        .as_f64()
        .map(|n| n as u32)
        .unwrap_or(if follow { 2 } else { count.max(2) });
    json!({"multiplier":frames,"dynamic":value["xemfgDynamic"].as_f64()==Some(1.0),"enabled":value["xemfgStandalone"].as_f64()==Some(1.0)})
}

pub(super) fn inspect(root: &Path, exe: &Path, manifest: &Value, profile: Option<&Path>) -> Value {
    let receipt = &manifest["graphicsRoute"];
    let scene = manifest["route"] == "mfg-scene-feed";
    let xe = !scene || receipt["vendor"] == "xemfg";
    let intel = pack(INTEL);
    let mut result = json!({"route":manifest["route"],"exePath":exe,"engine":if xe{"XeSS"}else{"DLSS"},
        "neural":false,"multiplier":null,"dynamic":null,"enabled":null,"filesPresent":false});
    copy_keys(
        &mut result,
        receipt,
        &["version", "mfgPackageId", "intelPackageId"],
    );
    if let Some(version) = receipt["intelVersion"].as_str().filter(|s| !s.is_empty()) {
        result["intelVersion"] = version.into();
    } else if xe {
        result["intelVersion"] = intel["version"].clone();
    }
    if scene {
        result["vendor"] = if xe { "xemfg" } else { "nvidia" }.into();
        result["streamlineInstalled"] = (!xe).into();
        result["xeMfgInstalled"] = xe.into();
        result["controlRel"] = MOD_CONTROL.into();
    }
    let read = || -> Result<Value> {
        let mut values = json!({});
        let dir = exe.parent().unwrap_or(root);
        let local = |name: &str| checked(dir, name);
        let proxy = local(PROXY)?;
        let hash = if !scene && string(&receipt["providerSha256"]).is_empty() {
            &receipt["files"][relative(root, &proxy)]
        } else {
            &receipt["providerSha256"]
        };
        let engine = by_version(&receipt["version"], hash, profile);
        ensure!(
            !scene || engine["capabilities"]["sceneFeed"] == true,
            "当前场景输入引擎指纹无法识别。"
        );
        let provider = if engine.is_object() {
            &engine
        } else {
            member(pack(MOD), "/MFGUnlocker.dll")
        };
        let notice = &pack(NOTICE)["files"][0];
        let mut intact = (string(&receipt["mfgPackageId"]).is_empty() || engine.is_object())
            && matches(&proxy, provider)
            && matches(&local(basename(string(&notice["path"])))?, notice);
        if xe {
            for spec in items(&intel["files"]) {
                let name = basename(string(&spec["path"]));
                let expected = if !string(&receipt["intelPackageId"]).is_empty() {
                    &receipt["intelFiles"][name]
                } else {
                    spec
                };
                intact = intact && matches(&local(&format!("{XESS_FOLDER}/{name}"))?, expected);
            }
        } else {
            for spec in items(&engine["streamlineFiles"]) {
                intact = intact && matches(&local(string(&spec["name"]))?, spec);
            }
        }
        if intact {
            values["providerVersion"] = if engine.is_object() {
                &engine["version"]
            } else {
                &pack(MOD)["version"]
            }
            .clone();
        }
        let requested = if scene {
            MOD_CONTROL
        } else {
            receipt["controlRel"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or(if engine["capabilities"]["modFolder"] == true {
                    MOD_CONTROL
                } else {
                    CONTROL
                })
        };
        let mut path = local(requested)?;
        if !path.exists() && requested == MOD_CONTROL && local(CONTROL)?.exists() {
            path = local(CONTROL)?;
        }
        values["controlRel"] = relative(dir, &path).replace('\\', "/").into();
        values["filesPresent"] = (intact && path.exists()).into();
        let checked = (|| -> Result<()> {
            let data = control::read(&path, CONTROL)?
                .ok_or_else(|| anyhow::anyhow!("缺少 {requested}"))?;
            let off = engine["capabilities"]["xemfgOffFrame"] == true;
            control::validate(&data, off, CONTROL)?;
            if !scene {
                values["xeMode"] = if data["xemfgStreamline"] == 2 {
                    "compatibility"
                } else {
                    "auto"
                }
                .into();
            }
            copy_keys(
                &mut values,
                &state(&data, xe, off),
                &["multiplier", "dynamic", "enabled"],
            );
            Ok(())
        })();
        if let Err(error) = checked {
            values["error"] = error.to_string().into();
        }
        Ok(values)
    };
    match read() {
        Ok(Value::Object(values)) => result.as_object_mut().unwrap().extend(values),
        Err(error) => result["error"] = error.to_string().into(),
        _ => {}
    }
    result
}
