//! Classify an artifact using its exact member fingerprints. A package that is
//! accepted into the cache is not necessarily eligible for direct replacement.
use super::*;
use crate::{hardware::models, storage::optiscaler};
use patches::Index;
fn reason(component: &str) -> Option<&'static str> {
    Some(match component {
        "anr" => "ANR 完整包需要匹配宿主、模型数据、内核和配置格式，新组合需要一起适配。",
        "anr-addon" => "ANR 附加包依赖现有 OptiScaler 宿主的提供程序接口和配套模型数据。",
        "xemfg-intel" => {
            "XeSS 帧生成与 XeLL 需要同一 SDK 的接口、签名和许可核验；插件路线使用宿主自带的运行库。"
        }
        "feeder" => "Feeder 的客户端、宿主、着色器和叠加层控制协议需要成组匹配。",
        "reshade" => {
            "该来源提供 ReShade 版本记录，游戏路线需要配套的插件加载器和 Vulkan 注册文件。"
        }
        "streamline" => "Streamline 插件、加载器和 NGX 运行库按安装路线成组匹配。",
        "renodx-nr" => "神经渲染插件还需要核对叠加层控制接口和已知驱动兼容问题。",
        "renodx-multipass" => "多通道插件还需要核对神经渲染通道及参数与当前宿主的兼容性。",
        "mfg-renodx" => "该插件只支持已核验的 DLSS-G 版本组合和对应的控制接口。",
        _ => return None,
    })
}
fn route(reason: &str) -> Value {
    json!({"kind":"route","ready":false,"assessment":"route","gameSelectable":true,"label":"游戏页可选","reason":reason})
}
fn unverified(reason: &str) -> Value {
    json!({"kind":"pending","ready":false,"assessment":"unsupported","label":"未验证","reason":reason})
}
fn failed(reason: &str) -> Value {
    json!({"kind":"pending","ready":false,"assessment":"unsupported","label":"验证未通过","reason":reason,"patchCheck":true,"verificationIssue":"failed"})
}
fn pending(reason: &str) -> Value {
    json!({"kind":"pending","ready":false,"assessment":"verify","label":"下载后自动核验","reason":reason,"patchCheck":true})
}
fn legacy() -> Value {
    json!({"kind":"route","ready":false,"assessment":"route","gameSelectable":false,"legacyOnly":true,
    "label":"仅供维护旧安装","reason":"此 sm86 版本仅供已安装它的游戏继续使用。新安装请选择原版。"})
}
fn legacy_sm86(p: &Value) -> bool {
    p["component"] == "sm86" && p["repository"] == providers()["sm86-complete"]["repo"]
}
fn checked(mut v: Value) -> Value {
    v["patchCheck"] = json!(true);
    v
}
fn plugin() -> Value {
    json!({"kind":"selectable","ready":true,"assessment":"supported","gameSelectable":true,"patchCheck":true,"label":"可选择",
    "reason":"此发布包与已适配的插件指纹一致，可在已启用该插件的游戏中选择。"})
}
pub(super) fn files_match(expected: &[Value], actual: &[Value]) -> bool {
    expected.len() == actual.len()
        && expected.iter().all(|f| {
            actual.iter().any(|a| {
                f["rel"] == a["rel"] && f["sha256"] == a["sha256"] && f["size"] == a["size"]
            })
        })
}
fn basename(v: &Value) -> &str {
    text(v).rsplit(['/', '\\']).next().unwrap_or_default()
}
fn zip(f: &Value) -> bool {
    text(&f["rel"]).to_lowercase().ends_with(".zip")
}
fn paired(p: &Value) -> bool {
    let c = text(&p["component"]);
    let names = rows(&definitions()[c]["files"]);
    if names.len() != 1 {
        return false;
    }
    let files = rows(&p["files"]);
    let packs = rows(&runtime::catalog()["packs"])
        .iter()
        .filter(|v| v["component"] == c);
    if p["contentId"].is_string()
        && packs.clone().any(|v| {
            v["id"] == p["id"]
                && p["contentId"] == v["contentId"]
                && files.len() == rows(&v["files"]).len()
                && files
                    .iter()
                    .zip(rows(&v["files"]))
                    .all(|(a, b)| a["path"] == b["path"] && a["sha256"] == b["sha256"])
        })
    {
        return true;
    }
    let (name, digest) = if p["files"].is_array() {
        let [f] = files else { return false };
        (text(&f["rel"]), &f["sha256"])
    } else {
        (text(&p["name"]), &p["sha256"])
    };
    name.eq_ignore_ascii_case(text(&names[0]))
        && packs.into_iter().any(|v| {
            rows(&v["files"])
                .iter()
                .any(|f| basename(&f["path"]).eq_ignore_ascii_case(name) && f["sha256"] == *digest)
        })
}
fn runtime_compat(c: &str, files: &Value) -> Value {
    if c == "xemfg-intel" {
        return checked(route(
            "已核验 XeSS 帧生成与 XeLL 组合，可在独立 XeMFG 路线选择。",
        ));
    }
    let native = c == "dlss-rr" || !paired(&json!({"component":c,"files":files}));
    json!({"kind":"selectable","ready":true,"assessment":"supported","gameSelectable":true,"patchCheck":true,"nativeOnly":native,"label":"可选择",
        "reason":if native{"可替换游戏原生的同功能 DLL；使用固定运行库的路线需要单独适配。"}else{"已核验运行库的功能、版本和加载接口，可在有匹配文件的游戏中选择。"}})
}
fn feeder(p: &Value) -> Option<&'static str> {
    for (version, digest) in [
        (
            "1.17.0",
            "11a96b36ae89ef75b3cff0e03849db35591143fe4df171986502905809469e12",
        ),
        (
            "1.19.0",
            "9cc19e28f8fb4e216ea61621fdf6443e207e338ec639979ab335503c75f48f36",
        ),
    ] {
        if !p["files"].is_array()
            && p["sha256"] == digest
            && (!p["provider"].is_string() || p["tag"] == format!("v{version}"))
        {
            return Some(version);
        }
        let expected = patches::FEEDER
            .iter()
            .filter_map(|name| {
                let mut f = patches::feeder_member(version, name)?.clone();
                f["rel"] = json!(name.rsplit('/').next()?);
                Some(f)
            })
            .collect::<Vec<_>>();
        if (p["trustedAdapter"] == true
            || p["archiveSha256"] == digest
            || rows(&p["releaseArchives"])
                .iter()
                .any(|a| a["sha256"] == digest))
            && files_match(&expected, rows(&p["files"]))
        {
            return Some(version);
        }
    }
    None
}
fn checked_release(p: &Value, checks: &Index) -> Option<Value> {
    let c = text(&p["component"]);
    let plugins = matches!(c, "renodx-nr" | "renodx-multipass");
    if !plugins
        && !matches!(
            c,
            "dlss-sr" | "dlss-fg" | "dlss-rr" | "xemfg-intel" | "feeder"
        )
    {
        return None;
    }
    let archived = [&p["sha256"], &p["archiveSha256"]]
        .into_iter()
        .chain(rows(&p["releaseArchives"]).iter().map(|a| &a["sha256"]))
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    let records = if p["provider"].is_string() {
        checks.release(p).into_iter().collect::<Vec<_>>()
    } else {
        archived
            .iter()
            .flat_map(|s| {
                checks
                    .archives
                    .get(&(c.into(), (*s).into()))
                    .into_iter()
                    .flatten()
            })
            .collect::<Vec<_>>()
    };
    let files = rows(&p["files"]);
    let listed = p["files"].is_array();
    let verified = records
        .iter()
        .filter_map(|r| r.get("runtime"))
        .filter(|r| !listed || files_match(rows(&r["files"]), files))
        .collect::<Vec<_>>();
    if c == "feeder"
        && let Some(version) = verified
            .first()
            .and_then(|r| r["stackVersion"].as_str())
            .or_else(|| feeder(p))
    {
        return Some(checked(route(&format!(
            "此包匹配 Feeder {version}，可在游戏页的底层运行库设置中选择对应组合。"
        ))));
    }
    if let Some(r) = verified.first() {
        let mut state = if plugins {
            plugin()
        } else {
            runtime_compat(c, &r["files"])
        };
        let mut names = Vec::new();
        for r in verified {
            if r["version"] != p["version"] && !names.contains(&r["version"]) {
                names.push(r["version"].clone())
            }
        }
        if listed && !names.is_empty() {
            state["releaseVersions"] = json!(names)
        }
        return Some(state);
    }
    if (!listed || files.iter().any(zip))
        && let Some(issue) = records.iter().find_map(|r| r["issue"].as_str())
    {
        return Some(failed(text(&patches::rules()["reasons"][issue])));
    }
    if files.iter().any(zip)
        || c == "dlss-sr" && p["source"] == "RankFTW/rhi-repo" && !archived.is_empty() && !paired(p)
    {
        return Some(unverified(
            reason(c).unwrap_or("尚未核验此发布包与当前运行库系列的兼容性。"),
        ));
    }
    if c == "xemfg-intel"
        && let Some(base) = pack(c)
    {
        let expected = rows(&base["files"])
            .iter()
            .map(|f| {
                let mut q = f.clone();
                q["rel"] = json!(basename(&f["path"]));
                q
            })
            .collect::<Vec<_>>();
        if files_match(&expected, files)
            || !listed
                && p["sha256"] == base["sha256"]
                && (!p["provider"].is_string() || p["url"] == base["url"])
            || p["trustedAdapter"] == true
                && p["id"] == base["id"]
                && p["contentId"] == base["contentId"]
        {
            return Some(runtime_compat(c, &Value::Null));
        }
    }
    if c == "dlss-rr" && paired(p) {
        return Some(runtime_compat(c, &Value::Null));
    }
    if plugins && !listed {
        let pin = &patches::rules()["runtime"]["plugins"][if c == "renodx-nr" {
            "renodx"
        } else {
            "multipass"
        }]["pin"]["archive"];
        if p["url"] == pin[1] && p["sha256"] == pin[2] {
            return Some(plugin());
        }
    }
    if patches::offer(p).is_some() {
        return Some(pending(if plugins {
            "下载后核对插件指纹与包内文件。与已适配插件相同的重打包版本可在游戏页选择。"
        } else if c == "feeder" {
            "下载后逐项比对 Feeder 客户端、宿主、着色器和 Vulkan 层；与已有组合完全匹配才可选择。"
        } else {
            "下载后核对发布包、签名、实际接口和配套文件，通过后可在对应游戏路线选择。"
        }));
    }
    matches!(text(&p["provider"]), "rhi-sr" | "rhi-fg" | "rhi-rr")
        .then(|| unverified("该发布包不在已核验的运行库系列内，需要确认接口和游戏路线。"))
}
fn patch_compatibility(p: &Value, checks: &Index) -> Option<Value> {
    let c = text(&p["component"]);
    let provider = text(&p["provider"]);
    let files = rows(&p["files"]);
    let listed = p["files"].is_array();
    let trusted = p["trustedAdapter"] == true;
    let sha = p["archiveSha256"]
        .as_str()
        .or_else(|| p["sha256"].as_str())
        .or_else(|| {
            files
                .iter()
                .find(|f| zip(f))
                .and_then(|f| f["sha256"].as_str())
        })
        .unwrap_or_default();
    let record = if provider.is_empty() {
        checks.archive(c, sha)
    } else {
        checks.release(p)
    };
    let known = if c == "optiscaler" {
        storage::optiscaler::releases()
    } else {
        rows(&runtime::catalog()["packs"])
    };
    if let Some(r) = record {
        if let Some(issue) = r["issue"]
            .as_str()
            .filter(|_| !listed || files.iter().any(zip))
            && !(files.len() == 1
                && known.iter().any(|k| {
                    (c == "optiscaler" || k["component"] == c)
                        && k["sha256"] == files[0]["sha256"]
                        && k["url"].is_string()
                        && basename(&k["url"]) == files[0]["rel"]
                }))
        {
            return Some(failed(text(&patches::rules()["reasons"][issue])));
        }
        if let Some(managed) = r.get("pack").or_else(|| r.get("release"))
            && r["pack"]["component"].as_str().unwrap_or("optiscaler") == c
            && (!listed
                || files.len() == 1
                    && files[0]["sha256"] == sha
                    && files[0]["size"] == managed["size"]
                    && zip(&files[0])
                || r["pack"].is_object()
                    && trusted
                    && p["id"] == managed["id"]
                    && p["contentId"] == managed["contentId"])
        {
            return Some(checked(if legacy_sm86(managed) {
                legacy()
            } else {
                route("已核验此补丁的文件、配置和配套依赖，可在对应游戏路线中选择。")
            }));
        }
    }
    let pending_patch = if record.is_none() && patches::offer(p).is_some() {
        Some(pending(
            "下载后会核对发行渠道、加载接口、文件布局和配套依赖。通过后可在游戏页选择。",
        ))
    } else if record.is_none()
        && ["stale", "prerelease", "withdrawn"]
            .iter()
            .any(|&k| p[k] == true)
    {
        let mut current = p.clone();
        for k in ["stale", "prerelease", "withdrawn"] {
            current[k] = Value::Bool(false)
        }
        patches::offer(&current).map(|_| {
            checked(unverified(
                if providers()[provider]["releaseTag"].is_string() && p["prerelease"] == true {
                    "此渠道共用预发布标签。只有已核验的具体构建可用，刷新列表不会解除限制。"
                } else {
                    "此发布记录尚未核验，请检查更新后选择当前的正式版本。"
                },
            ))
        })
    } else {
        None
    };
    if matches!(c, "encore" | "mfg-universal") {
        let engine = describe_with_index(c, p, checks);
        let supported = engine["compatible"] == true;
        if !supported && pending_patch.is_some() {
            return pending_patch;
        }
        if engine["releaseMismatch"] == true {
            return Some(failed("发布版本与已知原包的版本不同，需要重新核对。"));
        }
        let mismatch = engine["noticeMismatch"] == true || engine["streamlineMismatch"] == true;
        let mut out = json!({"kind":if supported{"route"}else{"pending"},"ready":false,"label":engine["label"],
            "assessment":if supported{"route"}else if !files.is_empty(){"unsupported"}else{"verify"},"gameSelectable":supported,
            "reason":if supported || mismatch{text(&engine["reason"])}else if !files.is_empty(){"此 DLL 尚未进入 NeuralFrame 的引擎支持目录，当前未提供对应部署与参数支持。"}
                else{"尚未取得可识别的 DLL 指纹；发布名称或压缩包版本不能确认应用支持。"},"engine":engine});
        if engine["autoVerified"] == true {
            out["patchCheck"] = json!(true)
        }
        if mismatch {
            out["verificationIssue"] = json!("failed")
        }
        return Some(out);
    }
    let archive = if !listed {
        p["sha256"].as_str()
    } else if files.len() == 1 && zip(&files[0]) {
        files[0]["sha256"].as_str()
    } else {
        None
    };
    let supported = known.iter().find(|r| {
        let exact = archive.is_some_and(|s| r["sha256"] == s);
        if c == "optiscaler" {
            exact
                || r["sha256"] == p["archiveSha256"]
                    && files.iter().any(|f| f["sha256"] == r["host"]["sha256"])
        } else {
            r["component"] == c
                && (exact || trusted && p["id"] == r["id"] && p["contentId"] == r["contentId"])
        }
    });
    if let Some(v) = supported {
        let expected = (c == "optiscaler")
            .then(|| optiscaler::build(text(&v["version"])))
            .flatten()
            .and_then(|b| b["provider"].as_str());
        if !provider.is_empty()
            && (p["url"] != v["url"]
                || p["size"] != v["size"]
                || expected.is_some_and(|k| k != provider))
        {
            return pending_patch
                .or_else(|| Some(failed("此来源或发布版本与已核验的原包不同，需要重新核对。")));
        }
        return Some(if legacy_sm86(v) {
            legacy()
        } else {
            route("该版本的文件和配置已适配，可在对应游戏路线中选择并预览。")
        });
    }
    if c == "sm86" && p["version"] == "0.4.3-bugfix" {
        let mut data = unverified("作者已确认此版存在加载问题，建议改用 0.4.3-bugfix2。");
        data["verificationIssue"] = json!("known-issue");
        data["label"] = json!("已知加载问题");
        return Some(data);
    }
    pending_patch
}

pub fn compatibility(p: &Value, checks: &Index) -> Value {
    let component = text(&p["component"]);
    let def = &definitions()[component];
    let trusted = p["trustedAdapter"] == true;
    if trusted && matches!(text(&p["id"]), "sm86-native-sr" | "sm86-native-fg") {
        return json!({"kind":"route","ready":false,"assessment":"route-version","label":"不可单独替换","reason":"此运行库是 sm86 原生模式的配套文件，请在游戏页选择相应路线。"});
    }
    if let Some(v) = checked_release(p, checks) {
        return v;
    }
    if matches!(
        component,
        "encore" | "mfg-universal" | "sm86" | "sm86-delta" | "optiscaler"
    ) && let Some(v) = patch_compatibility(p, checks)
    {
        return v;
    }
    if def["pinned"] == true || def["internal"] == true {
        return json!({"kind":"internal","ready":false,"assessment":"internal","label":"随软件提供","reason":"此组件由 NeuralFrame 随软件维护，不能在组件库单独替换版本。"});
    }
    let files = rows(&p["files"]);
    if matches!(component, "anr" | "anr-addon")
        && let Some(base) = pack(component)
    {
        if p["provider"].is_string() && p["sha256"] == base["sha256"] && p["url"] != base["url"] {
            return failed("此来源或发布版本与已核验的原包不同，需要重新核对。");
        }
        if p["sha256"] == base["sha256"]
            || files.len() == 1
                && files[0]["sha256"] == base["sha256"]
                && files[0]["size"] == base["size"]
            || trusted && p["id"] == base["id"] && p["contentId"] == base["contentId"]
        {
            return route("此完整组合的指纹已适配，可在游戏页选择对应的 ANR 安装路线。");
        }
    }
    if def["managedRoute"] == true
        || matches!(component, "feeder" | "reshade" | "preloader" | "optiscaler")
    {
        return json!({"kind":"route","ready":false,"assessment":if trusted{"route"}else{"route-version"},"label":"由安装路线成组管理",
            "reason":if trusted{"这是安装路线使用的配套组合，由游戏页统一部署所需宿主、运行库或加载器。"}else{reason(component).unwrap_or("该组件需要成组安装；当前安装路线没有开放这个单独版本的替换入口。")}});
    }
    if matches!(component, "dlss-sr" | "dlss-nr") || paired(p) {
        return json!({"kind":"selectable","ready":true,"assessment":"supported","label":"可选择",
            "reason":if component=="dlss-nr"{"允许选择模型；应用前还会核对文件身份、实际 GPU 架构和游戏路线。"}else{"允许选择此组件；应用前仍需校验文件并检查游戏的功能支持。"}});
    }
    let identified = !files.is_empty()
        || matches!(
            text(&p["name"]).to_lowercase().rsplit('.').next(),
            Some("dll" | "asi" | "addon32" | "addon64")
        ) && digest_id(&text(&p["sha256"]).to_lowercase());
    if (p["provider"].is_string() || identified)
        && let Some(message) = reason(component)
    {
        return unverified(message);
    }
    if identified {
        unverified("文件已有身份记录，但 NeuralFrame 尚未提供此版本的部署与参数支持。")
    } else {
        json!({"kind":"pending","ready":false,"assessment":"verify","label":"文件身份待确认","reason":"目前只有发布包信息，需要取得文件指纹后再核对程序部署支持。"})
    }
}
pub fn model_requirements(p: &Value) -> Option<Value> {
    if p["component"] != "dlss-nr" {
        return None;
    }
    let files = rows(&p["files"]);
    let sha = p["dllSha256"].as_str().or_else(|| {
        files
            .iter()
            .find(|f| clean_name(f).rsplit('/').next() == Some("nvngx_dlssnr.dll"))
            .and_then(|f| f["sha256"].as_str())
    });
    if let Some(sha) = sha {
        if let Some(m) = models::catalog().iter().find(|m| m["sha256"] == sha) {
            return Some(json!({"architectures":m["architectures"],"source":"fingerprint"}));
        }
        if let Some(f) = files.iter().find(|f| {
            f["rel"] == "nvngx_dlssnr.dll"
                && f["sha256"] == sha
                && !rows(&f["architectures"]).is_empty()
        }) {
            return Some(json!({"architectures":f["architectures"],"source":"binary"}));
        }
    } else if p["provider"] == "rhi-nr" {
        let tag = text(&p["tag"]);
        let id = if tag == "dlssnr-310.8.0" {
            "310.8.0-stock"
        } else {
            tag.strip_prefix("dlssnr-").unwrap_or(tag)
        };
        if let Some(m) = models::catalog().iter().find(|m| m["id"] == id) {
            return Some(json!({"architectures":m["architectures"],"source":"catalog"}));
        }
    }
    None
}

pub fn validate_replacement(component: &str, p: &Value, checks: &Index) -> Result<Value> {
    ensure!(
        p["component"] == component,
        "所选包与目标组件不匹配，请重新选择。"
    );
    let status = compatibility(p, checks);
    if status["ready"] == true {
        return Ok(status);
    }
    let name = definitions()[component]["name"]
        .as_str()
        .unwrap_or(component);
    if status["kind"] == "route" && status["gameSelectable"] == true {
        bail!("请在游戏页通过对应安装路线应用「{name}」。")
    }
    if status["assessment"] == "route-version" {
        bail!("「{name}」由安装路线成组管理，不能单独替换。")
    }
    bail!(
        "「{name}」无法单独替换（{}）。",
        status["label"].as_str().unwrap_or("未验证")
    )
}
impl Library {
    pub fn validate_selection(&self, selection: &Value) -> Result<Value> {
        ensure!(selection.is_object(), "无效的版本选择");
        let checks = Index::read(&self.profile);
        let mut clean = json!({});
        for (component, id) in entries(selection) {
            if id.is_null() || id == "" || id == false || id == 0 {
                continue;
            }
            let p = self.package(text(id))?;
            validate_replacement(component, &p, &checks)?;
            self.verify(&p)?;
            clean[component] = id.clone()
        }
        Ok(clean)
    }
    pub fn select(&self, dir: &Path, selection: &Value) -> Result<Value> {
        let clean = self.validate_selection(selection)?;
        let mut profile = self.game_profile(dir)?;
        let mut policies = json!({});
        for k in ["encore", "mfg-universal", "optiscaler"] {
            if let Some(v) = profile["policies"].get(k) {
                policies[k] = v.clone()
            }
        }
        for (k, id) in entries(&clean) {
            policies[k] = json!({"mode":"pinned","packageId":id})
        }
        profile["policies"] = policies;
        profile["selected"] = clean;
        write_json(&self.profile_file(dir)?, &profile)?;
        self.mark_used(&profile["selected"])?;
        Ok(json!({"ok":true}))
    }
    pub fn packages(&self, checks: &Index) -> Result<Vec<Value>> {
        let mut catalog = self.catalog()?;
        let mut packages = catalog["packages"]
            .take()
            .as_array_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        for p in &mut packages {
            ensure!(p.is_object(), "组件记录损坏：catalog.json");
            p["compatibility"] = compatibility(p, checks);
            if matches!(text(&p["component"]), "encore" | "mfg-universal") {
                p["engine"] = describe_with_index(text(&p["component"]), p, checks);
            }
            if let Some(r) = model_requirements(p) {
                p["modelRequirements"] = r
            }
            p["present"] = json!(self.present(p));
        }
        Ok(packages)
    }
}
