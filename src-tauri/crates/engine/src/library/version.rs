//! Version-resource data from the already-open PE. Keep resource-free vendor
//! libraries eligible and reject affirmative evidence of a different product.
use crate::pe::Pe;
use regex::Regex;
use std::{path::Path, sync::LazyLock};

#[derive(Default)]
pub struct Version(Vec<u8>);

fn wide_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn wide_text(bytes: &[u8]) -> String {
    let words: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes)
        .collect();
    String::from_utf16_lossy(&words)
}

impl Version {
    pub fn read(pe: &mut Pe) -> Self {
        Self(pe.version_blob().ok().flatten().unwrap_or_default())
    }
    pub fn open(file: &Path) -> Self {
        Pe::open(file)
            .ok()
            .flatten()
            .map(|mut pe| Self::read(&mut pe))
            .unwrap_or_default()
    }
    pub fn mentions(&self, text: &str) -> bool {
        if self.0.is_empty() {
            return false;
        }
        let needle = wide_bytes(text);
        needle.is_empty() || self.0.windows(needle.len()).any(|w| w == needle)
    }
    fn value(&self, key: &str) -> Option<String> {
        let needle = wide_bytes(&format!("{key}\0"));
        let offset = self.0.windows(needle.len()).position(|w| w == needle)?;
        let start = (offset + needle.len()).next_multiple_of(4);
        let bytes = self.0.get(start..)?;
        let end = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .position(|w| *w == [0, 0])
            .map_or(bytes.len(), |n| n * 2);
        Some(wide_text(&bytes[..end]).trim().to_owned())
    }
    pub fn product(&self) -> Option<String> {
        self.value("ProductName").filter(|s| {
            !s.is_empty() && s.encode_utf16().count() <= 160 && !s.bytes().any(|b| b < 32)
        })
    }
    pub fn number(&self) -> Option<String> {
        static VALUE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"[0-9]+(?:\s*[.,]\s*[0-9]+){1,3}").unwrap());
        if let Some(pos) = self
            .0
            .windows(4)
            .position(|v| v == [0xbd, 0x04, 0xef, 0xfe])
            && pos + 24 <= self.0.len()
        {
            let at =
                |index: usize| u16::from_le_bytes([self.0[pos + index], self.0[pos + index + 1]]);
            let fixed = format!("{}.{}.{}.{}", at(10), at(8), at(14), at(12));
            if fixed != "0.0.0.0" {
                return Some(fixed);
            }
        }
        for name in ["FileVersion", "ProductVersion"] {
            if let Some(text) = self.value(name)
                && let Some(value) = VALUE.find(&text)
            {
                return Some(
                    value
                        .as_str()
                        .split(['.', ','])
                        .map(str::trim)
                        .collect::<Vec<_>>()
                        .join("."),
                );
            }
        }
        None
    }

    pub fn matches_nvidia(&self, feature: &str) -> bool {
        static FG: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"nvidia dlss[- ]g(?-u:\b)|dlss frame generation").unwrap()
        });
        static NR: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"nvidia dlssnr(?-u:\b)|dlss neural rendering").unwrap());
        static SR: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"nvidia deep learning super\s*sampling|dlss super resolution").unwrap()
        });
        let info = wide_text(&self.0).to_lowercase();
        let has = |names: &[&str]| names.iter().any(|name| info.contains(name));
        if has(&[
            "intel corporation",
            "amd fidelityfx",
            "advanced micro devices",
            "microsoft corporation",
            "reshade",
            "optiscaler",
        ]) {
            return false;
        }
        if info.contains("sl.dlss_g plugin") {
            return feature == "sl-fg";
        }
        if has(&["nvidia streamline", "ngx runtime library"]) {
            return false;
        }
        if FG.is_match(&info) {
            return feature == "fg";
        }
        if NR.is_match(&info) {
            return feature == "nr";
        }
        if info.contains("dlss ray reconstruction") {
            return feature == "rr";
        }
        !SR.is_match(&info) || feature == "sr"
    }

    pub fn matches_upscaler(&self, name: &str) -> bool {
        static ORIGINAL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?-u:\b)(libx(?:ess(?:_dx11|_fg)?|ell)\.dll)\x00").unwrap()
        });
        let info = wide_text(&self.0).to_lowercase();
        let intel = name.starts_with("libxess");
        let has = |names: &[&str]| names.iter().any(|name| info.contains(name));
        if has(&[
            "nvidia corporation",
            "microsoft corporation",
            "reshade",
            "optiscaler",
        ]) {
            return false;
        }
        if has(&["intel corporation", "xess sdk", "xell sdk"]) {
            return intel && ORIGINAL.captures(&info).is_none_or(|c| &c[1] == name);
        }
        if has(&["advanced micro devices", "amd fidelityfx"]) {
            if intel
                || (name.ends_with("_vk.dll")
                    && has(&["amd fidelityfx (directx)", "dx12 amd fidelityfx library"]))
                || (name.ends_with("_dx12.dll")
                    && has(&["amd fidelityfx (vulkan)", "vk amd fidelityfx library"]))
            {
                return false;
            }
            if info.contains("amd fidelityfx upscaler") {
                return name.starts_with("amd_fidelityfx_upscaler_");
            }
            if info.contains("amd fidelityfx frame generation") {
                return name.starts_with("amd_fidelityfx_framegeneration_");
            }
            if info.contains("loader library") {
                return name.starts_with("amd_fidelityfx_loader_");
            }
            if info.contains("vk amd fidelityfx library") {
                return name == "amd_fidelityfx_vk.dll";
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_and_string_versions_and_contradictory_dll_identities() {
        let mut bytes = vec![0; 24];
        bytes[..4].copy_from_slice(&[0xbd, 0x04, 0xef, 0xfe]);
        bytes[8..16].copy_from_slice(&[8, 0, 54, 1, 1, 0, 2, 0]);
        assert_eq!(Version(bytes).number().as_deref(), Some("310.8.2.1"));
        let metadata = Version(wide_bytes("FileVersion\0 v2, 4,3 \0"));
        assert_eq!(metadata.number().as_deref(), Some("2.4.3"));
        let sr = Version(wide_bytes("NVIDIA Deep Learning Super Sampling"));
        assert!(sr.matches_nvidia("sr"));
        assert!(!sr.matches_nvidia("fg"));
        let intel = Version(wide_bytes("Intel Corporation\0libxess_fg.dll\0"));
        assert!(intel.matches_upscaler("libxess_fg.dll"));
        assert!(!intel.matches_upscaler("libxess.dll"));
        assert!(!intel.matches_nvidia("fg"));
    }
}
