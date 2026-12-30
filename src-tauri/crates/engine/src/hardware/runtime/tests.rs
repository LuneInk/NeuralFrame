use super::*;
use std::fs;

const NOW: u64 = 1_768_000_000_000;
const BIRTH: &str = "134067000000000001";

fn process() -> Value {
    json!({"pid":77, "startedAt":NOW-20000, "processBirth":BIRTH,"modules":[], "moduleError":null})
}

fn sample(lines: &str, previous: Option<&History>) -> History {
    let log = json!({"text":lines, "file":"ReShade.log", "fileId":"file-1", "birth":NOW-80000,
        "mtime":NOW, "size":lines.len(), "head":lines, "offset":0});
    History::observe(&Tail::from_value(&log), &process(), NOW as f64, previous)
}

#[test]
fn appended_event_requires_a_complete_line_in_the_current_session() {
    let mut lines = "开头\r\ntelemetry nr[evals=10".to_owned();
    let baseline = sample(&lines, None);
    lines.push_str("]\r\ntelemetry nr[evals=2");
    let partial = sample(&lines, Some(&baseline));
    assert!(partial.events.is_empty());
    lines.push_str("]\r\n");
    let current = sample(&lines, Some(&partial));
    assert_eq!(current.events.len(), 1);
    assert_eq!(current.events[0]["line"], "telemetry nr[evals=2]");
    let rewrite = sample(
        &format!("修改过的日志{lines}telemetry nr[evals=7]\n"),
        Some(&current),
    );
    assert!(rewrite.events.is_empty());
    let truncated = sample("telemetry nr[evals=1]\n", Some(&current));
    assert!(truncated.events.is_empty());
}

#[test]
fn event_history_deduplicates_before_applying_the_40_line_limit() {
    let baseline = sample("baseline\n", None);
    let mut lines = String::from("baseline\n");
    for n in 0..45 {
        lines.push_str(&format!("telemetry nr[evals={n}]\n"));
    }
    lines.push_str("telemetry nr[evals=0]\n");
    let history = sample(&lines, Some(&baseline));
    assert_eq!(history.events.len(), 40);
    assert_eq!(history.events[0]["line"], "telemetry nr[evals=5]");
    assert_eq!(history.events[39]["line"], "telemetry nr[evals=44]");
}

#[test]
fn byte_tail_discards_a_split_line_and_tracks_the_absolute_offset() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("ReShade.log");
    let first = "字".repeat(MAX_LOG as usize / 3 + 1) + "telemetry nr[evals=7]\r\n";
    let last = "telemetry nr[evals=0]\n";
    fs::write(&path, format!("{first}{last}"))?;
    let tail = Tail::read(&path).unwrap();
    assert_eq!(tail.log["offset"], first.len());
    assert_eq!(tail.log["text"], last);
    assert_eq!(tail.log["size"], first.len() + last.len());
    Ok(())
}

#[test]
fn status_rejects_another_process_with_the_same_pid_and_adjacent_filetime() {
    let mut log = json!({"mtime":NOW,"text":format!(r#"{{"pid":77,"processBirth":{BIRTH}}}"#)});
    assert!(evidence::status(&log, &process(), NOW as f64).is_some());
    log["text"] = json!(r#"{"pid":77,"processBirth":134067000000000002}"#);
    assert!(evidence::status(&log, &process(), NOW as f64).is_none());
}

#[test]
fn a_shared_root_log_cannot_be_attributed_to_one_of_multiple_executables() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("Game");
    let bin = root.join("Bin");
    let exe = bin.join("Game.exe");
    let host = bin.join("host64");
    fs::create_dir_all(&host)?;
    let mut proc = process();
    let now = super::super::now();
    proc["startedAt"] = json!(now - 20000);
    proc["exe"] = json!(exe);
    let stamp = chrono::DateTime::from_timestamp_millis(now as i64)
        .unwrap()
        .to_rfc3339();
    let log = format!("{stamp} telemetry nr[evals=23]\n");
    fs::write(root.join("ReShade.log"), &log)?;
    let mut scan = json!({"chosen":{"path":exe,"bitness":64}, "exeCandidates":[{"path":root.join("Other.exe")}]});
    let inspect = |scan: &Value| {
        Detector::default().probe(&root, scan, tmp.path(), super::super::now, |_| {
            Ok(json!({"processes":[proc]}))
        })
    };
    assert_eq!(inspect(&scan)["nr"]["state"], "not_loaded");
    fs::write(host.join("dlss5-feed-host.log"), &log)?;
    assert_eq!(inspect(&scan)["nr"]["state"], "not_loaded");
    scan["chosen"]["bitness"] = json!(32);
    assert_eq!(inspect(&scan)["nr"]["evaluatedFrames"], 23);
    scan["chosen"]["bitness"] = json!(64);
    scan["exeCandidates"] = json!([]);
    assert_eq!(inspect(&scan)["nr"]["evaluatedFrames"], 23);
    Ok(())
}
