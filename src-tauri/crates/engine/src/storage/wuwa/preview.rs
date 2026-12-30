//! Final cross-installer checks. Resolve ownership against the *disk* state,
//! then authorize only the specific hashes produced by a validated pair swap.
use super::{
    ownership::{Ownership, legacy},
    resources::{addons, matches_resource, resources},
    *,
};
use anyhow::ensure;

fn protected(root: &Path) -> Result<HashSet<String>> {
    let index = resources(root)?.context("Missing resource list")?;
    let mut names = index.into_keys().collect::<HashSet<_>>();
    let bin = root.join(CLIENT).parent().unwrap().to_owned();
    let disk = Transaction::begin_restore(root, true)?;
    let owned = Ownership::inspect(&disk, &bin)?;
    names.extend(owned.engine.files);
    names.extend(owned.model.files);
    names.extend(owned.signed);
    names.insert(key(&root.join(INDEX)));
    names.insert(key(&bin.join(ENGINE_RECEIPT)));
    Ok(names)
}
pub fn protected_component_files(root: Option<&Path>) -> impl Fn(&Path) -> bool + use<> {
    let names = root.map(protected);
    move |file| match &names {
        None => false,
        Some(Err(_)) => true,
        Some(Ok(items)) => items.contains(&key(file)),
    }
}

pub(super) fn conflict(owners: &Ownership, name: &str, rel: &str) -> anyhow::Error {
    let engine = owners.engine.files.contains(name);
    let model = owners.model.files.contains(name);
    if engine && model {
        return fail(format!(
            "RTXManager 的加载器和模型都在使用 {rel}。请先在 RTXManager 中还原这两项。"
        ));
    }
    if !engine && !model {
        return fail(format!(
            "{rel} 属于 RTXManager 独立加载器。检测到 RTXManager 独立加载器 version.dll，找不到 NeuralFrame 的历史安装记录。请先在 RTXManager 中还原后再应用。"
        ));
    }
    if engine && !owners.engine.valid {
        return fail(format!(
            "为保护 {rel}，已停止写入。RTXManager 的加载器记录与当前 version.dll 不匹配，或使用了其他加载器。请先在 RTXManager 中还原该方案。"
        ));
    }
    if model && !owners.model.valid {
        return fail(format!(
            "为保护 {rel}，已停止写入。RTXManager 的模型归属记录无效或与当前文件不匹配。请先在 RTXManager 中修复或还原后重试。"
        ));
    }
    fail(format!(
        "{rel} 由 RTXManager 管理。请先在 RTXManager 中还原对应组件后重试。"
    ))
}

pub fn check_preview(
    root: &Path,
    dir: &Path,
    changes: &[Value],
    tx: &Transaction,
    kind: &str,
    user_data: Option<&Path>,
) -> Result<()> {
    let index = resources(root)?;
    let bin = root.join(CLIENT).parent().unwrap().to_owned();
    let disk = Transaction::begin_restore(dir, true)?;
    let owners = Ownership::inspect(&disk, &bin)?;
    let manifest = disk.active_manifest().ok().flatten().unwrap_or_default();
    let links = legacy(&disk, &manifest, &bin, &owners)?;
    let allowed_addons = if index.is_none() {
        addons(&bin)?
    } else {
        HashSet::new()
    };
    let named = |rel: &str| key(&bin.join(rel));
    let engine_receipt = named(ENGINE_RECEIPT);
    let model_receipt = named(MODEL_RECEIPT);
    let special = matches!(kind, "enhanced" | "restore");
    for row in changes
        .iter()
        .filter(|r| r["scope"] == "game" && r["action"] != "keep")
    {
        let rel = text(&row["rel"]);
        let path = child(dir, rel)?;
        let file = key(&path);
        let source = tx.source(&path);
        let recovered = kind == "restore"
            && source.is_some_and(|s| tx.recovered_sources.get(&file) == Some(&key(s)));
        let hash = row["after"]["sha256"].as_str();
        let granted = special
            && tx
                .wuwa_outputs
                .get(&file)
                .is_some_and(|v| v.as_deref() == hash);
        let engine_pair =
            granted && hash.is_some() && (file == engine_receipt || file == named(PROXY));
        let model_pair = granted
            && row["action"] == "replace"
            && hash.is_some()
            && (file == model_receipt || file == named(MODEL));
        let control = file == named(CONTROL) || file == named(MOD_CONTROL);
        let ui = file == named(UI) || file == named(MOD_UI);
        let allowed = recovered || engine_pair || model_pair || (granted && (control || ui));
        let owned = owners.owns(&file, links.tracked);
        ensure!(!owned || allowed, conflict(&owners, &file, rel));
        ensure!(
            file != engine_receipt || engine_pair || recovered,
            fail("加载器归属记录只能与已验证的独立加载器一起更新。")
        );
        ensure!(
            file != model_receipt || model_pair || recovered,
            fail("模型归属记录只能与已验证的神经渲染模型一起更新。")
        );
        let Some(index) = &index else {
            let tracked = manifest["route"] == "wuwa-proxy"
                && rows(&manifest["added"])
                    .iter()
                    .chain(rows(&manifest["replaced"]).iter().map(|item| &item["rel"]))
                    .any(|name| disk.safe(text(name)).is_ok_and(|p| key(&p) == file));
            let known_control =
                control && !owned && !inspect_proxy(&bin, &manifest, user_data).is_null();
            ensure!(
                special
                    && allowed_addons.contains(&file)
                    && (row["action"] != "replace" || tracked || allowed || known_control),
                fail(format!(
                    "当前渠道没有鸣潮官方资源清单，仅支持独立加载补丁文件；禁止修改游戏原有文件：{rel}"
                ))
            );
            continue;
        };
        let item = index.get(&file);
        if item.is_none() && file != key(&root.join(INDEX)) {
            continue;
        }
        if kind == "restore" {
            if let (Some(resource), Some(source)) = (item, source)
                && matches_resource(tx, source, resource)?
            {
                continue;
            }
            return Err(fail(format!(
                "备份与鸣潮当前版本不匹配，请先用启动器修复，再还原补丁：{rel}"
            )));
        }
        return Err(fail(format!(
            "此操作会改变鸣潮启动器校验的文件：{rel}。请从“画质与补帧”应用，并清除该组件的版本覆盖。"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_resource_list_limits_deployment_to_new_adjacent_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let bin = root.join(CLIENT).parent().unwrap().to_owned();
        fs::create_dir_all(&bin).unwrap();
        let tx = Transaction::begin(&bin, true).unwrap();
        let row = |rel: &str, action: &str| json!({"scope":"game","rel":rel,"action":action});
        let check = |row: Value, kind: &str| check_preview(root, &bin, &[row], &tx, kind, None);
        assert!(protected_component_files(Some(root))(&bin.join("file")));
        assert!(!protected_component_files(None)(&bin.join("file")));
        assert!(check(row(CONTROL, "add"), "enhanced").is_ok());
        assert!(check(row(CONTROL, "replace"), "enhanced").is_err());
        assert!(check(row(ENGINE_RECEIPT, "add"), "enhanced").is_err());
        assert!(check(row("game.dll", "add"), "enhanced").is_err());
        assert!(check(row(PROXY, "add"), "component-update").is_err());
    }
}
