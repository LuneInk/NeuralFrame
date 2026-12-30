//! A selected engine must match both its pinned package and the expected
//! role. Keep executable and license selection identical for every route.
use super::{journal::child, sha256};
use crate::{
    components::{self, Library, patches::Index},
    pe::Pe,
    review::rejected,
    runtime,
    scan::find_markers,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn rows(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn invalid(message: impl Into<String>) -> anyhow::Error {
    rejected("errComponentLibrary", message)
}

pub(super) fn checked(path: &Path, entry: &Value) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && (entry["size"].is_null() || entry["size"] == m.len()))
        && sha256(path).is_ok_and(|hash| entry["sha256"] == hash)
}

pub(super) fn member(pack: &str, name: &str) -> Option<&'static Value> {
    rows(&runtime::catalog()["packs"])
        .iter()
        .find(|v| v["id"] == pack)
        .and_then(|p| {
            rows(&p["files"]).iter().find(|f| {
                Path::new(text(&f["path"]))
                    .file_name()
                    .is_some_and(|n| n == name)
            })
        })
}

pub(super) struct Package {
    pub meta: Value,
    pub binary: PathBuf,
    pub notice: Option<PathBuf>,
}

pub(super) fn resolve(options: &Value, component: &str, id: &str) -> Result<Package> {
    let payload = Path::new(text(&options["payloadDir"]));
    let profile = Path::new(text(&options["userDataDir"]));
    let engine = &components::engines()[component];
    let name = text(&engine["name"]);
    ensure!(!name.is_empty(), invalid("未知的引擎组件"));
    let mut meta;
    let binary;
    let mut notice = None;
    if id.is_empty() {
        meta = components::recommended(component);
        let file = member(component, name)
            .filter(|f| f["sha256"] == meta["sha256"])
            .ok_or_else(|| invalid("推荐引擎组件清单不一致"))?;
        ensure!(
            !payload.as_os_str().is_empty(),
            invalid("缺少配套组件缓存目录")
        );
        binary = child(payload, text(&file["path"]))?;
        ensure!(
            checked(&binary, &meta),
            runtime::Missing::new(vec![format!("runtime:{component}")], vec![])
        );
        meta["packageId"] = Value::Null;
    } else {
        ensure!(
            !profile.as_os_str().is_empty(),
            invalid("无法读取引擎组件库")
        );
        let lib = Library::new(profile, Path::new(text(&options["resources"])));
        let pkg = lib.package(id)?;
        ensure!(
            pkg["component"] == component,
            invalid("所选包与目标组件不匹配，请重新选择。")
        );
        meta = components::describe_with_index(component, &pkg, &Index::read(profile));
        if meta["noticeMismatch"] == true || meta["streamlineMismatch"] == true {
            return Err(invalid(text(&meta["reason"])));
        }
        ensure!(
            meta["compatible"] == true,
            invalid("所选引擎版本未验证，请选择推荐版本或其他已验证版本。")
        );
        lib.verify(&pkg)?;
        let dir = lib.directory(&pkg)?;
        let file = rows(&pkg["files"])
            .iter()
            .find(|v| text(&v["rel"]).eq_ignore_ascii_case(name))
            .ok_or_else(|| invalid("引擎组件路径不正确"))?;
        binary = child(&dir, text(&file["rel"]))?;
        ensure!(
            checked(&binary, &meta),
            invalid("引擎组件文件与已验证版本不一致。")
        );
        let expected = meta
            .get("notice")
            .filter(|v| v.is_object())
            .unwrap_or(&engine["notice"]);
        if let Some(item) = rows(&pkg["files"])
            .iter()
            .find(|v| v["rel"] == expected["name"])
        {
            let file = child(&dir, text(&item["rel"]))?;
            ensure!(
                checked(&file, expected),
                invalid("请重新导入与引擎版本匹配的原版第三方声明。")
            );
            notice = Some(file);
        }
        meta["packageId"] = json!(id);
    }
    ensure!(
        Pe::open(&binary)?.is_some_and(|pe| pe.bitness(false, false) == Some(64))
            && !find_markers(&binary, &[text(&engine["marker"]).to_owned()])?.is_empty(),
        invalid(format!("引擎组件角色或架构不匹配：{name}"))
    );
    let expected = meta
        .get("notice")
        .filter(|v| v.is_object())
        .unwrap_or(&engine["notice"]);
    let pack = engine["noticePack"].as_str().unwrap_or(component);
    if notice.is_none()
        && expected.is_object()
        && !payload.as_os_str().is_empty()
        && let Some(item) =
            member(pack, text(&expected["name"])).filter(|x| x["sha256"] == expected["sha256"])
        && let Ok(file) = child(payload, text(&item["path"]))
        && checked(&file, expected)
    {
        notice = Some(file);
    }
    Ok(Package {
        meta,
        binary,
        notice,
    })
}
