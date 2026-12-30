//! Validate the complete resulting profile, so a one-field edit cannot leave
//! a hidden incompatibility between passes. Preserve unknown lines and BOM.
use super::*;
use crate::hardware::enhanced::ini;
use crate::storage::journal::key;

fn invalid() -> anyhow::Error {
    rejected(
        "errOptiSettings",
        "OptiScaler 构建或参数已变化，请刷新后重新预览。",
    )
}

fn pass_constraints(state: &Value, change: &Value) -> Result<()> {
    let edited = &change["values"];
    if !fields(edited)
        .any(|(key, _)| key == "Passes" || key.starts_with("Pass2") || key.starts_with("Pass3"))
    {
        return Ok(());
    }
    let values = &state["settings"];
    let count = text(&values["Passes"]).parse::<u8>().unwrap_or(1);
    let native = state["nativeVulkan"] == true;
    let mut independent = false;
    let mut borrowing = false;
    for n in [2, 3] {
        let prefix = format!("Pass{n}");
        let field = |key: &str| text(&values[format!("{prefix}{key}")]);
        let mut keys = fields(edited)
            .map(|(k, _)| k)
            .filter(|k| k.starts_with(&prefix));
        if n > count {
            if keys.next().is_some() {
                return Err(rejected(
                    "errOptiSettings",
                    "请先增加渲染次数，再修改对应轮次的参数。",
                ));
            }
            continue;
        }
        if field("Reapply") == "true" {
            if keys.any(|k| {
                k != &format!("{prefix}Reapply") && !matches!(text(&values[k]), "false" | "auto")
            }) {
                return Err(rejected(
                    "errOptiSettings",
                    "重复上一轮改动时不会运行模型，请先关闭重复。",
                ));
            }
            continue;
        }
        if field("WorkingScale") == "0.25" && field("SpatialCompression") == "true" {
            return Err(rejected(
                "errOptiSettings",
                "工作分辨率为 25% 时，请关闭外围压缩，或提高工作分辨率。",
            ));
        }
        if native && matches!(field("Transfer"), "2" | "4") {
            return Err(rejected(
                "errOptiSettings",
                "独立超分放大模式需要 DX12 或桥接到 DX12。",
            ));
        }
        independent |= rows(&CONTROLS["resolutionKeys"])
            .iter()
            .any(|suffix| !matches!(field(text(suffix)), "" | "auto"));
        borrowing |= field("BorrowBelow") == "true" || field("BorrowTransformer") == "true";
    }
    if borrowing && independent {
        return Err(rejected(
            "errOptiSettings",
            "计算复用要求所有轮次沿用首轮分辨率和缩放设置。",
        ));
    }
    if borrowing && native {
        return Err(rejected(
            "errOptiSettings",
            "原生 Vulkan 不支持计算复用，请使用 DX12 或桥接到 DX12。",
        ));
    }
    Ok(())
}

pub(super) fn changed(input: &str, change: &Value, version: &str, api: &str) -> Result<String> {
    if change.is_null() {
        return Ok(input.to_owned());
    }
    if !valid_change(change, version) {
        return Err(invalid());
    }
    let bom = if input.starts_with('\u{feff}') {
        "\u{feff}"
    } else {
        ""
    };
    let mut body = input[bom.len()..].to_owned();
    let read = |s: &str| {
        Config::parse(s)
            .and_then(|conf| settings(&conf, version, api))
            .ok_or_else(invalid)
    };
    read(&body)?;
    let enabled = &build(version).ok_or_else(invalid)?["capabilities"];
    let allowed = fields_for(enabled);
    for (name, value) in fields(&change["values"]) {
        let section = if allowed.get(name).is_some() {
            "DlssNr"
        } else {
            "DLSSG"
        };
        body = ini::edit_field(&body, section, name, Some(text(value)), &mut Vec::new());
    }
    if enabled["passes"] == true {
        pass_constraints(&read(&body)?, change)?;
    }
    Ok(format!("{bom}{body}"))
}

pub fn update(tx: &mut Transaction, config: &Value) -> Result<Value> {
    let exe = Path::new(text(&config["exePath"]));
    let api = text(&config["api"]);
    let change = &config["optiSettings"];
    let mut manifest = tx.active_manifest()?.ok_or_else(invalid)?;
    let receipt = &manifest["optiscaler"];
    let version = text(&receipt["version"]);
    if manifest["route"] != "optiscaler"
        || manifest["game"]["api"] != api
        || key(&tx.safe(text(&manifest["game"]["exe"]))?) != key(exe)
        || !valid_change(change, version)
        || host(exe, api, receipt).is_none()
    {
        return Err(invalid());
    }
    let file = child(exe.parent().ok_or_else(invalid)?, "OptiScaler.ini")?;
    let rel = tx.relative(&file)?;
    if !managed(&manifest, &rel) {
        return Err(invalid());
    }
    let bytes = tx.read(&file)?;
    let original = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
    let before = json!(crate::components::hash(&bytes));
    let result = changed(original, change, version, api)?;
    let files = acceleration::sync(tx, &mut manifest, config)?;
    if result != original {
        tx.write_tracked(
            &mut manifest,
            &file,
            result.as_bytes(),
            &json!({"kind":"config","expectedBefore":before}),
        )?;
    } else if files {
        tx.assert_file_state(&file, &before)?;
    }
    Ok(json!({"ok":true,"restartRequired":files||result!=original}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn edit(values: Value) -> Value {
        json!({"version":"0.10.17","values":values})
    }
    #[test]
    fn preserves_bom_unknown_fields_and_rejects_ambiguous_inputs() {
        let ch = edit(json!({"Passes":"2"}));
        let result = changed(
            "\u{feff}[DlssNr]\r\nPasses=1\r\nCustom=game\r\n",
            &ch,
            "0.10.17",
            "dxgi",
        )
        .unwrap();
        assert!(result.starts_with('\u{feff}'));
        assert!(result.contains("Custom=game\r\n"));
        assert!(changed("[DlssNr]\nPasses=1\npasses=3", &ch, "0.10.17", "dxgi").is_err());
        assert!(changed("[DlssNr]\nPasses=1", &ch, "0.10.11", "dxgi").is_err());
        assert!(!valid_change(&edit(json!({"Passes":2})), "0.10.17"));
        assert!(!valid_change(&edit(json!({"Unknown":"1"})), "0.10.17"));
    }
    #[test]
    fn rejects_unsupported_pass_combinations_and_allows_bridged_vulkan() {
        let values = edit(json!({"Passes":"2","Pass2Transfer":"2"}));
        let ini = "[DlssNr]\nPasses=1\n[Upscalers]\nVulkanUpscaler=dlss\n";
        assert!(changed(ini, &values, "0.10.17", "vulkan").is_err());
        assert!(
            changed(
                &ini.replace("=dlss", "=dlss_12"),
                &values,
                "0.10.17",
                "vulkan"
            )
            .is_ok()
        );
        for fields in [
            json!({"Pass3Reapply":"false"}),
            json!({"Passes":"2","Pass2BorrowBelow":"true","Pass2WorkingScale":"0.25"}),
            json!({"Passes":"2","Pass2Reapply":"true","Pass2Style":"1"}),
        ] {
            assert!(changed(ini, &edit(fields), "0.10.17", "dxgi").is_err());
        }
    }
}
