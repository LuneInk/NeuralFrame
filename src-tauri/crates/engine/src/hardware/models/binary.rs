//! Byte inspection only. Model DLLs are never loaded or executed.
use super::catalog;
use crate::{
    library::{inspection::stamp, version::Version},
    pe::Pe,
};
use aho_corasick::AhoCorasick;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File},
    io::{self, Cursor, Read, Seek, SeekFrom},
    path::Path,
    sync::{LazyLock, Mutex},
};

const CHUNK: usize = 1024 * 1024;
const FATBIN: &[u8; 8] = &[0x50, 0xed, 0x55, 0xba, 1, 0, 16, 0];
static PATTERNS: LazyLock<AhoCorasick> = LazyLock::new(|| {
    let mut patterns = vec![FATBIN.to_vec()];
    for text in [
        "DLSSNRGetStatsCallback",
        "DLSSNRComputeScalingRatioCallback",
        "nvngx_dlss.pdb",
        "nvngx_dlssd.pdb",
        "nvngx_dlssg.pdb",
        "nvngx_dlssnr.pdb",
        "NVSDK_NGX_D3D12_DLSSNR",
        "dlssnr",
    ] {
        patterns.push(text.as_bytes().to_owned());
    }
    for text in ["NVSDK_NGX_D3D12_DLSSNR", "dlssnr"] {
        patterns.push(text.encode_utf16().flat_map(u16::to_le_bytes).collect());
    }
    AhoCorasick::new(patterns).expect("NGX signatures")
});

#[derive(Default)]
struct Fatbin {
    counts: BTreeMap<u32, u64>,
    containers: u64,
}

impl Fatbin {
    fn read(&mut self, input: &mut (impl Read + Seek), pos: u64, size: u64) -> io::Result<()> {
        if size - pos < 16 {
            return Ok(());
        }
        input.seek(SeekFrom::Start(pos + 8))?;
        let mut value = [0; 8];
        input.read_exact(&mut value)?;
        let total = u64::from_le_bytes(value);
        if total == 0 || total >= 64 * 1024 * 1024 || total > size - pos - 16 {
            return Ok(());
        }
        self.containers += 1;
        let mut cur = pos + 16;
        let end = cur + total;
        while end - cur >= 64 {
            let mut header = [0; 32];
            input.seek(SeekFrom::Start(cur))?;
            input.read_exact(&mut header)?;
            let kind = u16::from_le_bytes(header[..2].try_into().unwrap());
            let header_size = u32::from_le_bytes(header[4..8].try_into().unwrap()) as u64;
            let body = u64::from_le_bytes(header[8..16].try_into().unwrap());
            if !matches!(kind, 1 | 2)
                || header_size < 64
                || body == 0
                || header_size > end - cur
                || body > end - cur - header_size
            {
                break;
            }
            let sm = u32::from_le_bytes(header[28..32].try_into().unwrap());
            *self.counts.entry(sm).or_default() += 1;
            cur += header_size + body;
        }
        Ok(())
    }

    fn describe(&self) -> Value {
        let architectures = self.counts.keys().map(u32::to_string).collect::<Vec<_>>();
        json!({"architectures":architectures,"smCounts":self.counts,"containerCount":self.containers})
    }
}

#[derive(Default)]
struct Symbols {
    mz: bool,
    matched: [bool; 11],
    fatbin: Fatbin,
}

impl Symbols {
    fn identity(&self, size: u64, path: &Path) -> Value {
        if size < 1024 {
            return json!({"validPe":false,"kind":"invalid","reason":"文件过小或无法读取"});
        }
        if !self.mz {
            return json!({"validPe":false,"kind":"not_pe","reason":"不是有效的 Windows PE 二进制文件"});
        }
        let m = &self.matched;
        let callbacks = m[1] || m[2];
        if !callbacks {
            for (found, kind, reason) in [
                (
                    m[3],
                    "dlss_sr",
                    "该文件实际为传统 DLSS Super Resolution (nvngx_dlss.dll)，而非 DLSS 5 神经渲染模型",
                ),
                (
                    m[4],
                    "dlss_rr",
                    "该文件实际为 DLSS Ray Reconstruction 光线重建 (nvngx_dlssd.dll)，而非 DLSS 5 神经渲染模型",
                ),
                (
                    m[5],
                    "dlss_fg",
                    "该文件实际为 DLSS Frame Generation 帧生成 (nvngx_dlssg.dll)，而非 DLSS 5 神经渲染模型",
                ),
            ] {
                if found {
                    return json!({"validPe":true,"kind":kind,"isNeuralRendering":false,"reason":reason});
                }
            }
        }
        // Both the PDB and source/features/dlssnr/ include the exact dlssnr marker.
        if callbacks || m[6..].contains(&true) {
            return json!({"validPe":true,"kind":"dlss_nr","isNeuralRendering":true,
                "hasDlssNrPdb":m[6],"hasDlssNrCallbacks":callbacks,"reason":null});
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        json!({"validPe":true,"kind":"unknown_dll","isNeuralRendering":false,
            "reason":format!("未检测到 NVIDIA NGX DLSS 5 Neural Rendering (Feature 18 / dlssnr) 内部特征符号: {name}")})
    }

    fn scan(
        &mut self,
        bytes: &[u8],
        start: u64,
        size: u64,
        input: &mut (impl Read + Seek),
    ) -> io::Result<()> {
        if start == 0 {
            self.mz = bytes.starts_with(b"MZ");
        }
        for found in PATTERNS.find_overlapping_iter(bytes) {
            let id = found.pattern().as_usize();
            if id == 0 {
                let pos = start + found.start() as u64;
                // A marker may be present in both overlapping chunks. Process
                // it only when its last byte first enters the scan window.
                if start == 0 || found.end() >= PATTERNS.max_pattern_len() {
                    self.fatbin.read(input, pos, size)?;
                }
            } else {
                self.matched[id] = true;
            }
        }
        Ok(())
    }
}

pub fn inspect_buffer(bytes: &[u8], path: &Path, fatbin: bool) -> io::Result<Value> {
    let mut symbols = Symbols::default();
    let size = bytes.len() as u64;
    if size >= 64 {
        symbols.scan(bytes, 0, size, &mut Cursor::new(bytes))?;
    }
    Ok(if fatbin {
        symbols.fatbin.describe()
    } else {
        symbols.identity(size, path)
    })
}

fn scan(file: &mut File, size: u64) -> io::Result<(String, Symbols)> {
    let overlap = PATTERNS.max_pattern_len() - 1;
    let mut bytes = vec![0; CHUNK + overlap];
    let mut digest = Sha256::new();
    let mut symbols = Symbols::default();
    let mut offset = 0;
    let mut tail = 0;
    while offset < size {
        let len = (size - offset).min(CHUNK as u64) as usize;
        // Fatbin descriptor reads seek independently of the hashing pass.
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut bytes[tail..tail + len])?;
        digest.update(&bytes[tail..tail + len]);
        symbols.scan(&bytes[..tail + len], offset - tail as u64, size, file)?;
        offset += len as u64;
        if offset < size {
            bytes.copy_within(tail + len - overlap..tail + len, 0);
            tail = overlap;
        }
    }
    Ok((format!("{:x}", digest.finalize()), symbols))
}

fn inspect_file(path: &Path, size: u64) -> io::Result<Value> {
    let mut file = File::open(path)?;
    let mut pe = Pe::open(path).ok().flatten();
    let bitness = pe.as_ref().and_then(|p| p.bitness(true, false));
    let version = pe.as_mut().and_then(|pe| Version::read(pe).number());
    let (hash, symbols) = scan(&mut file, size)?;
    let identity = symbols.identity(size, path);
    let nr = identity["isNeuralRendering"] == true;
    let fatbin = if nr {
        symbols.fatbin
    } else {
        Fatbin::default()
    };
    let valid = nr && bitness == Some(64) && !fatbin.counts.is_empty();
    let reason = if !identity["reason"].is_null() {
        identity["reason"].clone()
    } else if bitness != Some(64) {
        "DLSS 5 神经渲染运行时需要 x64 DLL。".into()
    } else if fatbin.counts.is_empty() {
        "DLL 内部未检测到有效的 CUDA Fatbin (0xBA55ED50) 神经网络核函数容器".into()
    } else {
        Value::Null
    };
    let known = catalog().iter().find(|item| item["sha256"] == hash);
    let (id, name) = if let Some(model) = known {
        (model["id"].clone(), model["name"].clone())
    } else if valid {
        (
            format!("custom-{}", &hash[..12]).into(),
            format!(
                "自定义 DLSS 5 NR ({})",
                version.as_deref().unwrap_or("版本未知")
            )
            .into(),
        )
    } else {
        (Value::Null, Value::Null)
    };
    let mut result = json!({"exists":true, "valid":valid,"filePath":path,"fileName":path.file_name().unwrap_or_default().to_string_lossy(),
        "size":size,"bitness":bitness,"version":version.as_deref().unwrap_or("0.0.0.0"),
        "sha256":hash,"kind":identity["kind"],"modelId":id,"modelName":name,"knownModel":known,"reason":reason});
    if let Some(nr) = identity.get("isNeuralRendering") {
        result["isNeuralRendering"] = nr.clone();
    }
    result
        .as_object_mut()
        .unwrap()
        .extend(fatbin.describe().as_object().unwrap().clone());
    Ok(result)
}

/// The key includes the volume, file ID, change time, size and last write
/// time. Filesystems lacking stable IDs bypass the cache. Imports force a read.
pub fn inspect(path: &Path, fresh: bool) -> Value {
    static CACHE: Mutex<VecDeque<(String, Value)>> = Mutex::new(VecDeque::new());
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let Ok(meta) = fs::metadata(&path) else {
        return json!({"exists":false,"valid":false,"reason":"文件不存在"});
    };
    if !meta.is_file() {
        return json!({"exists":false,"valid":false,"reason":"路径不是普通文件"});
    }
    let key = stamp(&path);
    if !fresh
        && let Some(key) = key.as_ref()
        && let Some((_, found)) = CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(k, v)| k == key && v["filePath"].as_str() == path.to_str())
    {
        return found.clone();
    }
    let result = match inspect_file(&path, meta.len()) {
        Ok(result) => result,
        Err(error) => {
            return json!({"exists":true,"valid":false,"reason":format!("读取失败: {error}")});
        }
    };
    if let Some(key) = key {
        if stamp(&path).as_ref() != Some(&key) {
            return json!({"exists":true,"valid":false,"reason":"读取失败: 文件已更改"});
        }
        let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|(_, old)| old["filePath"] != result["filePath"]);
        cache.push_front((key, result.clone()));
        cache.truncate(128);
    }
    result
}
