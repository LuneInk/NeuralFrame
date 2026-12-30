//! Preserve byte offsets across polls. Only a complete line that began in
//! this session may count as new. Do not bridge truncation or file rotation.
use super::*;
use crate::{hardware::adapters::has, storage};
use chrono::{Local, NaiveDateTime, TimeZone};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

pub(super) fn milliseconds(value: &Value) -> Option<f64> {
    if let Some(time) = value.as_f64() {
        return Some(time.trunc());
    }
    let iso = value.as_str()?.replacen(' ', "T", 1);
    if let Ok(date) = chrono::DateTime::parse_from_rfc3339(&iso) {
        return Some(date.timestamp_millis() as f64);
    }
    let date = NaiveDateTime::parse_from_str(&iso, "%Y-%m-%dT%H:%M:%S%.f").ok()?;
    Some(
        Local
            .from_local_datetime(&date)
            .earliest()?
            .timestamp_millis() as f64,
    )
}
fn filetime(raw: u64) -> f64 {
    let unix = raw as i128 - 116_444_736_000_000_000;
    (unix / 10_000) as f64 + (unix % 10_000) as f64 / 10_000.0
}
fn timestamp(line: &str, file: f64) -> Option<f64> {
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?-u:\b)(20[0-9]{2}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:[0-9]{2})?)(?-u:\b)").unwrap()
    });
    static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^\[?([0-9]{2}):([0-9]{2}):([0-9]{2})(?:[.:]([0-9]{1,3}))?").unwrap()
    });
    if let Some(cap) = DATE.captures(line) {
        return Some(milliseconds(&json!(&cap[1])).unwrap_or(f64::NAN));
    }
    let cap = CLOCK.captures(line)?;
    let millis = cap.get(4).map_or(0, |v| {
        format!("{:0<3}", v.as_str()).parse().unwrap_or_default()
    });
    let date = Local
        .timestamp_millis_opt(file as i64)
        .earliest()?
        .date_naive();
    let local = date.and_hms_milli_opt(
        cap[1].parse().ok()?,
        cap[2].parse().ok()?,
        cap[3].parse().ok()?,
        millis,
    )?;
    let convert = |d| {
        Local
            .from_local_datetime(&d)
            .earliest()
            .map(|v| v.timestamp_millis() as f64)
    };
    let current = convert(local)?;
    if current > file + 2000.0 {
        convert(local.checked_sub_days(chrono::Days::new(1))?)
    } else {
        Some(current)
    }
}

pub(super) struct Tail {
    pub log: Value,
    bytes: Vec<u8>,
}
impl Tail {
    pub fn from_value(log: &Value) -> Self {
        Self {
            bytes: text(&log["text"]).as_bytes().to_vec(),
            log: log.clone(),
        }
    }
    pub fn read(path: &Path) -> Option<Self> {
        let mut file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .ok()?;
        let stat = file.metadata().ok()?;
        if !stat.is_file() || storage::is_redirect(&stat) {
            return None;
        }
        let info = storage::replace::file_info(&file).ok()?;
        let size = stat.len();
        let n = size.min(MAX_LOG + 1);
        let mut offset = size - n;
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut bytes = vec![0; n as usize];
        file.read_exact(&mut bytes).ok()?;
        if size > MAX_LOG {
            let skip = bytes
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |i| i + 1);
            bytes.drain(..skip);
            offset += skip as u64;
        }
        file.rewind().ok()?;
        let mut head = vec![0; size.min(4096) as usize];
        file.read_exact(&mut head).ok()?;
        let birth = filetime(stat.creation_time());
        let mtime = filetime(stat.last_write_time());
        let index = (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64;
        let file_id = format!("{}:{index}:{birth}", info.dwVolumeSerialNumber);
        let log = json!({"file":path,"head":String::from_utf8_lossy(&head),"size":size,"offset":offset,"mtime":mtime,"birth":birth,
            "fileId":file_id,"text":String::from_utf8_lossy(&bytes)});
        Some(Self { log, bytes })
    }
    pub fn events(&self, proc: &Value, now: f64, prev: Option<(u64, u64)>) -> Vec<Value> {
        let log = &self.log;
        let mut out = vec![];
        let Some(start) = milliseconds(&proc["startedAt"]) else {
            return out;
        };
        let Some(mtime) = log["mtime"]
            .as_f64()
            .filter(|t| *t >= start && *t <= now + 2000.0)
        else {
            return out;
        };
        let head = text(&log["head"]);
        let complete = head.rsplit_once('\n').map_or("", |(s, _)| s);
        let init = complete.lines().find(|line| {
            has!(
                line,
                r"Initializing.*ReShade|ReShade.*initialized|RTXMFG build="
            )
        });
        let session = log["birth"].as_f64().is_some_and(|t| t >= start)
            || init
                .and_then(|s| timestamp(s, mtime))
                .is_some_and(|t| t >= start);
        let offset = log["offset"].as_u64().unwrap_or_default();
        let mut begin = offset;
        for bytes in self.bytes.split_inclusive(|&c| c == b'\n') {
            let Some(line) = bytes.strip_suffix(b"\n") else {
                break;
            };
            let from = begin;
            begin += bytes.len() as u64;
            let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line));
            if line.trim().is_empty() {
                continue;
            }
            let appended = prev.is_some_and(|(baseline, size)| from >= baseline && begin > size);
            if !session && !appended && !has!(&line, r"\b20\d\d-\d\d-\d\d[T ]\d\d:") {
                continue;
            }
            let Some(at) = timestamp(&line, mtime).or_else(|| appended.then_some(mtime)) else {
                continue;
            };
            if at.is_finite() && at >= start && at <= now + 2000.0 {
                out.push(json!({"line":line,"at":at,"file":log["file"]}));
            }
        }
        out
    }
}
pub(super) struct History {
    file_id: String,
    anchor: Vec<u8>,
    size: u64,
    baseline: u64,
    modified: f64,
    pub events: VecDeque<Value>,
}
impl History {
    fn continues(&self, tail: &Tail) -> bool {
        let log = &tail.log;
        let Some(end) = self
            .size
            .checked_sub(log["offset"].as_u64().unwrap_or_default())
            .map(|v| v as usize)
        else {
            return false;
        };
        log["fileId"] == self.file_id
            && log["size"].as_u64().is_some_and(|n| n >= self.size)
            && log["mtime"].as_f64().is_some_and(|t| t >= self.modified)
            && end >= self.anchor.len()
            && tail.bytes.get(end - self.anchor.len()..end) == Some(&self.anchor)
    }
    pub fn observe(tail: &Tail, proc: &Value, now: f64, previous: Option<&Self>) -> Self {
        let log = &tail.log;
        let size = log["size"].as_u64().unwrap_or_default();
        let previous = previous.filter(|last| last.continues(tail));
        let fresh = tail.events(proc, now, previous.map(|last| (last.baseline, last.size)));
        // A poll can reread a complete log. Deduplicate the entire observation
        // before keeping the last 40 events so an old repeated line cannot
        // displace a later independent event.
        let mut seen = HashSet::new();
        let mut events = VecDeque::new();
        let retained = previous.into_iter().flat_map(|h| &h.events);
        for line in retained.chain(&fresh) {
            if !events::relevant(text(&line["line"]))
                || !seen.insert((time(line).to_bits(), text(&line["line"])))
            {
                continue;
            }
            if events.len() == 40 {
                events.pop_front();
            }
            events.push_back(line);
        }
        let anchor = tail.bytes[tail.bytes.len().saturating_sub(64)..].to_vec();
        Self {
            file_id: text(&log["fileId"]).to_owned(),
            size,
            baseline: previous.map_or(size, |h| h.baseline),
            anchor,
            modified: log["mtime"].as_f64().unwrap_or_default(),
            events: events.into_iter().cloned().collect(),
        }
    }
}
