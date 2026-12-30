//! Discovery reads metadata only. Re-enumerate after the native consent
//! dialog, intersect with its exact list, and read bounded tails on one handle.
use super::*;
use crate::{components::path_key, library::compare_names, storage::is_redirect};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Seek, SeekFrom},
    os::windows::fs::OpenOptionsExt,
    path::Component,
};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

pub const TAIL_BYTES: u64 = 256 * 1024;
const FIXED: &[&str] = &[
    "RTXMFG-Universal.log",
    "RTXMFG-Universal.status.json",
    r"MFG-Unlocker\RTXMFG-Universal.status.json",
    "OptiScaler.log",
    "rtx-encore.jsonc",
    r"rtx-encore-logs\rtx-encore-status.json",
    "dlss5-feed.log",
    "ReShade.log",
    r"host64\dlss5-feed-host.log",
    r"host64\ReShade.log",
    "dlss5-feed-crash.dmp.txt",
];
static ENCORE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)^rtx-encore(?:(?:-[0-9]{1,10}-[0-9]{1,20})?(?:\.crash)?|\.log\.previous-(?:legacy|[0-9]{8}-[0-9]{6}-[0-9]{3}-[0-9]{1,10})|\.gpu-bootstrap)\.log$").unwrap()
});
static MFG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^RTXMFG-(?:[a-z0-9_-]+-[a-f0-9]{16}|Universal)\.log$").unwrap()
});

#[derive(Debug, Clone, serde::Serialize)]
pub struct Source {
    pub label: String,
    pub file: PathBuf,
    pub bytes: u64,
    #[serde(skip)]
    base: PathBuf,
}
fn ordinary(base: &Path, file: &Path) -> Option<fs::Metadata> {
    let mut current = base.to_owned();
    let mut result = None;
    for segment in file.strip_prefix(base).ok()?.components() {
        let Component::Normal(segment) = segment else {
            return None;
        };
        current.push(segment);
        let meta = fs::symlink_metadata(&current).ok()?;
        if is_redirect(&meta) {
            return None;
        }
        result = Some(meta);
    }
    result
}
#[derive(Default)]
struct Sources {
    seen: HashSet<String>,
    rows: Vec<Source>,
}
impl Sources {
    fn add(&mut self, dir: &Path, rel: &Path, label: String) {
        let file = dir.join(rel);
        if let Some(meta) = ordinary(dir, &file).filter(fs::Metadata::is_file)
            && self.seen.insert(path_key(&file))
        {
            self.rows.push(Source {
                label,
                file,
                bytes: meta.len(),
                base: dir.to_owned(),
            });
        }
    }
    fn recent(&mut self, dir: &Path, subdir: &str, pattern: &Regex, budget: usize) {
        let folder = dir.join(subdir);
        if !ordinary(dir, &folder).is_some_and(|m| m.is_dir()) {
            return;
        }
        let Ok(entries) = fs::read_dir(&folder) else {
            return;
        };
        let mut found = vec![];
        for entry in entries.take(budget).flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if pattern.is_match(&name)
                && let Some(meta) = ordinary(dir, &entry.path()).filter(fs::Metadata::is_file)
            {
                found.push((name, meta.modified().ok()));
            }
        }
        found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| compare_names(&a.0, &b.0, false)));
        let mut count = [0, 0];
        for (name, _) in found {
            let kind = usize::from(name.to_ascii_lowercase().ends_with(".crash.log"));
            if count[kind] >= 3 {
                continue;
            }
            count[kind] += 1;
            let rel = Path::new(subdir).join(name);
            self.add(dir, &rel, format!("game: {}", rel.display()));
        }
    }
    fn game(&mut self, dir: &Path) {
        for name in FIXED {
            self.add(dir, Path::new(name), format!("game: {name}"));
        }
        self.recent(dir, "MFG-Unlocker", &MFG, 256);
        self.recent(dir, "rtx-encore-logs", &ENCORE, 512);
    }
}
pub fn sources(game: &Path, exe_dir: Option<&Path>, profile: &Path) -> Vec<Source> {
    let mut found = Sources::default();
    let exe = exe_dir.filter(|p| !p.as_os_str().is_empty());
    if let Some(exe) = exe {
        found.game(exe);
    }
    if !game.as_os_str().is_empty() {
        found.add(
            game,
            Path::new(r"_DLSS5_Backup\manifest.json"),
            "install manifest".to_owned(),
        );
        if exe != Some(game) {
            found.game(game);
        }
    }
    if !profile.as_os_str().is_empty() {
        found.add(profile, Path::new("crash.log"), "app crash log".to_owned());
    }
    found.rows
}
fn tail(source: &Source) -> Result<String> {
    const INVALID: &str = "The log is no longer a regular file";
    let mut input = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&source.file)?;
    let info = input.metadata()?;
    ensure!(
        info.is_file()
            && !is_redirect(&info)
            && ordinary(&source.base, &source.file).is_some_and(|m| m.is_file()),
        INVALID
    );
    let bytes = info.len();
    let omitted = bytes.saturating_sub(TAIL_BYTES);
    let mut buf = vec![];
    input.seek(SeekFrom::Start(omitted))?;
    input.take(bytes - omitted).read_to_end(&mut buf)?;
    let data = String::from_utf8_lossy(&buf);
    if omitted == 0 {
        Ok(data.into_owned())
    } else {
        Ok(format!(
            "[the first {omitted} bytes are omitted; this is the end of the file]\n\n{data}"
        ))
    }
}
fn section(out: &mut String, title: &str, body: &str) {
    let rule = "=".repeat(72);
    out.push_str(&format!("{rule}\n{title}\n{rule}\n{body}\n"));
}
fn fact(key: &str, value: &Value) -> Result<Option<String>> {
    let scalar = |item: &Value, max| {
        facts::line(
            &item
                .as_str()
                .map_or_else(|| item.to_string(), str::to_owned),
            max,
        )
    };
    if value.is_null() || value == "" {
        return Ok(None);
    }
    if let Some(rows) = value.as_array() {
        let mut clean = vec![];
        for item in rows {
            if item.is_null() || item == "" {
                continue;
            }
            ensure!(
                !item.is_object() && !item.is_array(),
                "Diagnostic fact \"{key}\" contains a nested or unsupported value"
            );
            clean.push(scalar(item, 240));
        }
        return Ok((!clean.is_empty()).then(|| clean.join(", ")));
    }
    ensure!(
        !value.is_object(),
        "Diagnostic fact \"{key}\" cannot be a nested or unsupported value"
    );
    Ok(Some(scalar(value, 400)))
}
pub fn report(
    game: &Path,
    exe_dir: Option<&Path>,
    profile: &Path,
    facts: &Value,
    now: &str,
    approved: Option<&[Source]>,
) -> Result<(String, Vec<Source>)> {
    ensure!(
        facts.is_object() || facts.is_null(),
        "Diagnostic facts must be a plain object"
    );
    let mut found = sources(game, exe_dir, profile);
    if let Some(approved) = approved {
        let allowed: HashSet<_> = approved.iter().map(|s| path_key(&s.file)).collect();
        found.retain(|s| allowed.contains(&path_key(&s.file)));
    }
    let mut head = format!("NeuralFrame diagnostics\ngenerated: {now}");
    for (key, value) in facts.as_object().into_iter().flatten() {
        if key == "activity" && value.is_string() {
            continue;
        }
        let key = facts::line(key, 64);
        if !key.is_empty()
            && let Some(value) = fact(&key, value)?
        {
            head.push_str(&format!("\n{key}: {value}"));
        }
    }
    let mut out = String::new();
    section(&mut out, "Environment", &head);
    if let Some(activity) = facts["activity"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 512 * 1024)
    {
        section(&mut out, "Activity", activity.trim());
    }
    if found.is_empty() {
        section(
            &mut out,
            "Logs",
            "No log files were found for this game.\nRun the install once, launch the game, then save this again.",
        );
    }
    for source in &found {
        let body = tail(source).unwrap_or_else(|err| format!("Could not be read: {err}"));
        section(
            &mut out,
            &format!(
                "{}  ({}, {} bytes)",
                source.label,
                source.file.display(),
                source.bytes
            ),
            &body,
        );
    }
    Ok((out, found))
}
