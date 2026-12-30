//! A browsing-only cache, shared with the existing bounded cache index. A
//! native stamp has its own prefix so incompatible JS stamps become misses.
use crate::scan::find_markers;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs::File, os::windows::io::AsRawHandle, path::Path};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_BASIC_INFO, FILE_ID_INFO, FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx,
};

#[derive(Clone, Deserialize, Serialize)]
pub struct Entry {
    pub stamp: String,
    pub found: Vec<String>,
}

pub(crate) fn stamp(path: &Path) -> Option<String> {
    stamp_with_time(path).map(|(id, _)| id)
}

pub(crate) fn stamp_with_time(path: &Path) -> Option<(String, i64)> {
    let file = File::open(path).ok()?;
    let handle = file.as_raw_handle();
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut basic = FILE_BASIC_INFO::default();
    let mut id = FILE_ID_INFO::default();
    // SAFETY: the owned file keeps its handle alive and the two output buffers
    // match the requested Windows information classes and lengths exactly.
    unsafe {
        if GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        ) == 0
            || GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&raw mut id).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            ) == 0
        {
            return None;
        }
    }
    let identity = format!(
        "win1:{}:{:x}:{}:{}:{}",
        id.VolumeSerialNumber,
        u128::from_le_bytes(id.FileId.Identifier),
        meta.len(),
        basic.LastWriteTime,
        basic.ChangeTime
    );
    // Convert Windows 100 ns ticks since 1601 to Unix milliseconds.
    let changed_ms = basic.LastWriteTime.max(basic.ChangeTime) / 10_000 - 11_644_473_600_000;
    Some((identity, changed_ms))
}

#[derive(Default)]
pub struct Cache {
    entries: Option<HashMap<String, Entry>>,
    pub updates: Vec<(String, Entry)>,
}

impl Cache {
    pub fn new(entries: Option<Vec<(String, Entry)>>) -> Self {
        Self {
            entries: entries.map(|rows| rows.into_iter().collect()),
            updates: vec![],
        }
    }

    pub fn markers(&mut self, file: &Path, patterns: &[&str]) -> Vec<String> {
        let patterns: Vec<_> = patterns.iter().map(|s| (*s).to_owned()).collect();
        let Some(cache) = &mut self.entries else {
            return find_markers(file, &patterns).unwrap_or_default();
        };
        let identity = stamp(file);
        let key = serde_json::to_string(&(file, &patterns)).unwrap_or_default();
        if let Some(hit) = cache.get(&key)
            && identity.as_ref() == Some(&hit.stamp)
        {
            return hit
                .found
                .iter()
                .filter(|s| patterns.contains(s))
                .cloned()
                .collect();
        }
        // An unreadable or changing file must not leave a negative cache hit.
        let Ok(found) = find_markers(file, &patterns) else {
            return vec![];
        };
        if let Some(before) = identity
            && !key.is_empty()
            && stamp(file).as_ref() == Some(&before)
        {
            let row = Entry {
                stamp: before,
                found: found.clone(),
            };
            if self.updates.len() < 512 {
                cache.insert(key.clone(), row.clone());
                self.updates.push((key, row));
            }
        }
        found
    }
}
