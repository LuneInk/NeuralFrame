//! Check the extracted archive against the exact release contract. A new
//! archive may inherit compatibility only after layout, interface, product,
//! publisher and companion checks have all succeeded.
use super::*;
use crate::{archive, library::version::Version, pe::Pe, scan::find_markers};
use base64::prelude::*;
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Security::WinTrust::*,
    Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ},
};

type Files = BTreeMap<String, PathBuf>;
const GROUP_SIGNER: &str = "AlBkq8AM888tdZBoPjeJrhyqB7ndqa/zI+wE8lBW7B4=";
const SM86_BACKEND: &str = "50004b6f677d5896f48a5776b8e71469252b196ef32dd96ecc7f07f1c80a369e";
data!(feeder, "../../../../../../src/core/feeder-release.json");

fn check(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Acquire), "已取消下载。");
    Ok(())
}
fn issue(reason: &str) -> Value {
    json!({"issue":reason})
}
fn name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or_default()
}
fn open(path: &Path) -> Result<File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && !storage::is_redirect(&meta),
        "无效的组件路径"
    );
    Ok(file)
}
fn digest(file: &File, stop: &AtomicBool) -> Result<String> {
    let mut reader = file;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1024 * 1024];
    loop {
        check(stop)?;
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn abi(path: &Path) -> Option<String> {
    Pe::open(path).ok()??.interface_digest()
}

/// Use the signer attached to the verified WinTrust state. Reading a second,
/// unauthenticated certificate table would allow the pin and signature to
/// refer to different signers. Hash the public-key bits (GetPublicKey).
fn trusted_key(path: &Path) -> Option<String> {
    let file = open(path).ok()?;
    let wide = path
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let mut source = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        hFile: file.as_raw_handle(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut source },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_DISABLE_MD2_MD4,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: File, UTF-16 string, union member and state are live through
    // WTD_STATEACTION_CLOSE. All provider-owned pointers are checked while
    // the successful verification's state is still open. Never free them.
    unsafe {
        let result = WinVerifyTrust(std::ptr::null_mut(), &mut action, (&raw mut data).cast());
        let pin = (|| {
            if result != 0 || data.hWVTStateData.is_null() {
                return None;
            }
            let provider = WTHelperProvDataFromStateData(data.hWVTStateData);
            if provider.is_null() {
                return None;
            }
            let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
            if signer.is_null() {
                return None;
            }
            let cert = WTHelperGetProvCertFromChain(signer, 0)
                .as_ref()?
                .pCert
                .as_ref()?;
            let key = &cert.pCertInfo.as_ref()?.SubjectPublicKeyInfo.PublicKey;
            if key.pbData.is_null() || key.cbData == 0 {
                return None;
            }
            let bytes = std::slice::from_raw_parts(key.pbData, key.cbData as usize);
            Some(BASE64_STANDARD.encode(Sha256::digest(bytes)))
        })();
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(std::ptr::null_mut(), &mut action, (&raw mut data).cast());
        pin
    }
}
fn publisher(path: &Path, pin: &str, stop: &AtomicBool) -> Result<bool> {
    check(stop)?;
    let path = path.to_owned();
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("verify-publisher".into())
        .spawn(move || {
            let _ = send.send(trusted_key(&path));
        })?;
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        check(stop)?;
        match receive.recv_timeout(Duration::from_millis(50)) {
            Ok(key) => {
                check(stop)?;
                return Ok(key.as_deref() == Some(pin));
            }
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < end => (),
            Err(_) => return Ok(false),
        }
    }
}

fn feeder_release(plan: &Value, files: &Files, stop: &AtomicBool) -> Result<Value> {
    let stack = text(&plan["stackVersion"]);
    let mut expected = FEEDER.iter().copied().collect::<HashSet<_>>();
    expected.extend(
        entries(&feeder()["hashes"])
            .map(|(rel, _)| rel.as_str())
            .filter(|p| p.starts_with("layer-")),
    );
    expected.insert("Verify-DLSS5Feeder.ps1");
    if stack == "1.19.0" {
        expected.insert("dlss5-feed-helper.addon64");
    }
    if files
        .keys()
        .any(|p| p != "READ-ME-FIRST.txt" && !expected.contains(p.as_str()))
    {
        return Ok(issue("layout"));
    }
    for rel in expected {
        check(stop)?;
        let Some((path, spec)) = files.get(rel).zip(feeder_member(stack, rel)) else {
            return Ok(issue("files"));
        };
        if spec["sha256"] != digest(&open(path)?, stop)? {
            return Ok(issue("files"));
        }
    }
    let members = FEEDER
        .iter()
        .map(|&rel| {
            let spec = feeder_member(stack, rel).expect("all feeder files were verified");
            json!({"rel":rel,"sha256":spec["sha256"],"size":spec["size"]})
        })
        .collect::<Vec<_>>();
    Ok(json!({"members":members}))
}
fn intel_layout(files: &Files, stop: &AtomicBool) -> Result<Option<Value>> {
    static SAMPLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^bin/(?:basic_sample_(?:frame_generation|low_latency|super_resolution_(?:dx11|dx12|vk))\.exe|basic_sample_shaders/.+\.(?:spv|hlsl))$").unwrap()
    });
    let runtime = &rules()["runtime"];
    let headers = &runtime["headers"];
    for rel in files.keys() {
        let folded = rel.to_ascii_lowercase();
        let known = runtime["intelDlls"].get(rel).is_some()
            || matches!(
                rel.as_str(),
                "bin/libxess.dll" | "bin/libxess_dx11.dll" | "bin/DroidSans.ttf"
            );
        if folded.starts_with("bin/") && !known && !SAMPLE.is_match(rel)
            || (folded.starts_with("inc/xell/") || folded.starts_with("inc/xess_fg/"))
                && headers.get(rel).is_none()
        {
            return Ok(Some(issue("layout")));
        }
    }
    for (rel, sha) in entries(headers) {
        let Some(path) = files.get(rel) else {
            return Ok(Some(issue("files")));
        };
        if *sha != digest(&open(path)?, stop)? {
            return Ok(Some(issue("files")));
        }
    }
    Ok(None)
}
fn runtime_binary(plan: &Value, path: &Path, rel: &str) -> bool {
    static VERSION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^1\.3\.[0-9]+\.[0-9]+$").unwrap());
    let nvidia = plan["rule"].is_object();
    let contract = if nvidia {
        &plan["rule"]
    } else {
        &rules()["runtime"]["intelDlls"][rel]
    };
    if contract["abi"].as_str().is_none() || abi(path).as_deref() != contract["abi"].as_str() {
        return false;
    }
    let info = Version::open(path);
    let Some(version) = info.number() else {
        return false;
    };
    if nvidia {
        version == format!("{}.0", text(&plan["version"]))
            && info.matches_nvidia(text(&contract["feature"]))
    } else {
        VERSION.is_match(&version)
            && !compare_versions(&version, text(&contract["minimum"])).is_lt()
            && info.mentions(name(rel))
    }
}
fn runtime_release(plan: &Value, files: &Files, stop: &AtomicBool) -> Result<Value> {
    static NOTES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^(?:(?:NVIDIA[-_ ])?(?:LICENSE|NOTICE)|README|CHANGELOG)(?:\.(?:txt|md))?$",
        )
        .unwrap()
    });
    let names = rows(&plan["paths"]);
    if !names.iter().all(|v| files.contains_key(text(v))) {
        return Ok(issue("layout"));
    }
    if plan["stackVersion"].is_string() {
        return feeder_release(plan, files, stop);
    }
    if plan["rule"].is_object() || plan["plugin"].is_object() {
        if files
            .keys()
            .any(|path| !names.iter().any(|p| *p == path.as_str()) && !NOTES.is_match(path))
        {
            return Ok(issue("layout"));
        }
    } else if let Some(result) = intel_layout(files, stop)? {
        return Ok(result);
    }
    let mut members = Vec::new();
    for item in names {
        check(stop)?;
        let rel = text(item);
        let path = &files[rel];
        let file = open(path)?;
        let sha = digest(&file, stop)?;
        if plan["plugin"].is_object() {
            if plan["plugin"]["sha256"] != sha {
                return Ok(issue("plugin"));
            }
        } else if rel.ends_with(".dll") {
            if !runtime_binary(plan, path, rel) {
                return Ok(issue("binary"));
            }
            let known = rows(&runtime::catalog()["packs"]).iter().any(|p| {
                p["component"] == plan["component"]
                    && rows(&p["files"])
                        .iter()
                        .any(|f| name(text(&f["path"])) == name(rel) && f["sha256"] == sha)
            });
            let key = if plan["rule"].is_object() {
                "nvidiaKey"
            } else {
                "intelKey"
            };
            if !known && !publisher(path, text(&rules()["runtime"][key]), stop)? {
                return Ok(issue("signer"));
            }
        } else if !pack("xemfg-intel").is_some_and(|p| {
            rows(&p["files"])
                .iter()
                .any(|f| f["archivePath"] == rel && f["sha256"] == sha)
        }) {
            return Ok(issue("files"));
        }
        members.push(json!({"rel":rel,"sha256":sha,"size":file.metadata()?.len()}));
    }
    Ok(json!({"members":members}))
}

fn declared_files(path: &Path, version: &str) -> Option<HashMap<String, Value>> {
    let mut source = open(path).ok()?;
    if source.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    source.read_to_end(&mut bytes).ok()?;
    let data: Value = serde_json::from_slice(&bytes).ok()?;
    let bundle = &data["bundle"];
    if data["project"] != "dlssg"
        || data["configuration"] != "Release"
        || bundle["version"] != version
        || bundle["runtime_packaged"] != true
        || bundle["runtime_path"] != "dlssg_sm86/runtime/nvngx_dlssg.dll"
        || bundle["backend_path"] != "dlssg_sm86/backend/sm86_backend.dll"
        || bundle["kernel_pack_path"] != "dlssg_sm86/kernels/fg_kernels.dll"
        || data["build_checks"]["passed"] != true
    {
        return None;
    }
    let mut files = HashMap::new();
    for row in data["files"].as_array()? {
        if files
            .insert(row["path"].as_str()?.to_owned(), row.clone())
            .is_some()
        {
            return None;
        }
    }
    if files.get(text(&bundle["runtime_path"]))?["sha256"] != bundle["runtime_sha256"]
        || files.get("dlssg_sm86/sr/nvngx_dlss.dll")?["sha256"] != bundle["sr_runtime_sha256"]
    {
        return None;
    }
    Some(files)
}
fn host_contract(host: &Path, plan: &Value) -> Result<bool> {
    let rule = &plan["rule"];
    if rule["abi"].as_str().is_none() || abi(host).as_deref() != rule["abi"].as_str() {
        return Ok(false);
    }
    let markers = rows(&rule["markers"])
        .iter()
        .map(|v| text(v).to_owned())
        .collect::<Vec<_>>();
    if find_markers(host, &markers)?.len() != markers.len() {
        return Ok(false);
    }
    if !rule["template"].is_string() {
        let Some(version) = Version::open(host).number() else {
            return Ok(false);
        };
        if plan["baseVersion"] != version.split('.').take(3).collect::<Vec<_>>().join(".") {
            return Ok(false);
        }
    }
    Ok(true)
}
fn release(candidate: &Value, plan: &Value, files: &Files, stop: &AtomicBool) -> Result<Value> {
    static DOCUMENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\.(md|png|svg|html)$").unwrap());
    static NOTICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)license|notice").unwrap());
    let rule = &plan["rule"];
    let mut paths = BTreeMap::new();
    for (rel, file) in files {
        let Some(key) = member(rel, text(&plan["prefix"])) else {
            return Ok(issue("layout"));
        };
        if paths.insert(key, (rel, file)).is_some() {
            return Ok(issue("layout"));
        }
    }
    let mut layout = paths
        .keys()
        .filter(|p| !DOCUMENT.is_match(p) || NOTICE.is_match(p))
        .collect::<Vec<_>>();
    layout.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    if hash(serde_json::to_vec(&layout)?) != rule["shape"] {
        return Ok(issue("layout"));
    }
    let Some((_, host)) = paths.get(text(&rule["host"])) else {
        return Ok(issue("layout"));
    };
    // Pin the host for the entire assessment. All independent PE, signature
    // and digest reads refer to this one file until the result is complete.
    let _pin = open(host)?;
    if !host_contract(host, plan)? {
        return Ok(issue("binary"));
    }
    let provider = text(&candidate["provider"]);
    let declared = if provider == "sm86" {
        let Some(table) = files
            .get("manifest.json")
            .and_then(|p| declared_files(p, text(&plan["baseVersion"])))
        else {
            return Ok(issue("files"));
        };
        Some(table)
    } else {
        None
    };
    if providers()[provider]["releaseTag"].is_string() && !publisher(host, GROUP_SIGNER, stop)? {
        return Ok(issue("signer"));
    }
    let Some(expected) = expected_files(rule) else {
        return Ok(issue("layout"));
    };
    let mut members = Vec::new();
    for spec in expected {
        check(stop)?;
        let Some(&(rel, path)) = paths.get(text(&spec["key"])) else {
            return Ok(issue("layout"));
        };
        let source = open(path)?;
        let sha = digest(&source, stop)?;
        let size = source.metadata()?.len();
        if let Some(declared) = &declared
            && declared
                .get(rel)
                .is_none_or(|row| row["sha256"] != sha || row["size"] != size)
        {
            return Ok(issue("files"));
        }
        let different = spec.get("sha256").is_some_and(|v| *v != sha)
            || spec.get("size").is_some_and(|v| *v != size);
        if different
            && spec["key"] != rule["host"]
            && !(rule["template"].is_string()
                && spec["dest"] == "dlssg_sm86/backend/sm86_backend.dll"
                && abi(path).as_deref() == Some(SM86_BACKEND))
        {
            return Ok(issue("files"));
        }
        members.push(json!({"rel":rel,"sha256":sha,"size":size}));
    }
    if provider == "encore" {
        let notice = rows(&engines()["encore"]["versions"])
            .iter()
            .find(|v| v["version"] == "2.5.2")
            .map(|v| &v["notice"]["sha256"]);
        let Some((_, path)) = paths.get("THIRD-PARTY-NOTICES.md") else {
            return Ok(issue("files"));
        };
        if notice != Some(&json!(digest(&open(path)?, stop)?)) {
            return Ok(issue("files"));
        }
    }
    if provider == "optiscaler-presr" && !runtime::validate_companion(&companion()["streamline"]) {
        return Ok(issue("companion"));
    }
    Ok(json!({"members":members}))
}

pub fn assess(candidate: &Value, unpacked: &Path, stop: &AtomicBool) -> Result<Value> {
    check(stop)?;
    let Some(plan) = published(candidate) else {
        return Ok(Value::Null);
    };
    let meta = unpacked.symlink_metadata()?;
    ensure!(
        meta.is_dir() && !storage::is_redirect(&meta),
        "不能导入符号链接"
    );
    let mut entries = Vec::new();
    archive::collect(unpacked, unpacked, &mut entries)?;
    check(stop)?;
    let files = entries.into_iter().collect::<Files>();
    if plan["runtime"] == true {
        runtime_release(&plan, &files, stop)
    } else {
        release(candidate, &plan, &files, stop)
    }
}
