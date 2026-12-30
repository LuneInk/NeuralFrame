//! One active scan per desktop. The task ID is checked at both boundaries of
//! every directory read so replacing a task cannot append a stale row.
use super::{Result, Value, create, json};
use crate::components::now;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    pub id: String,
    status: &'static str,
    total: usize,
    started_at: String,
    finished_at: Option<String>,
    current_game: Option<String>,
    rows: Vec<Value>,
    row_dirs: Vec<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'static str>,
    #[serde(skip)]
    stopped: bool,
}

impl Batch {
    pub fn new(total: usize) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            status: "running",
            total,
            started_at: now(),
            finished_at: None,
            current_game: None,
            rows: Vec::new(),
            row_dirs: Vec::new(),
            report: None,
            message: None,
            stopped: false,
        }
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.status == "running" && self.id == id
    }
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    pub fn begin(&mut self, name: &str) -> Option<Value> {
        if self.status != "running" || self.stopped {
            return None;
        }
        self.current_game = Some(name.to_owned());
        Some(
            json!({"taskId":self.id,"status":"running","total":self.total,"index":self.rows.len(),"currentGame":name}),
        )
    }

    pub fn append(&mut self, row: Value, dir: &Path) -> Value {
        self.current_game = None;
        self.rows.push(row);
        self.row_dirs.push(dir.to_owned());
        json!({"taskId":self.id,"status":"running","total":self.total,"index":self.rows.len(),"currentGame":null,"row":self.rows.last(),"dir":dir})
    }

    /// Stopping between games keeps the current in-flight result. Replacing a
    /// running scan settles it immediately and invalidates its ID at the host.
    pub fn finish(&mut self, failed: bool) -> Result<Option<Value>> {
        if self.status != "running" {
            return Ok(None);
        }
        let status = if failed {
            "error"
        } else if self.stopped {
            "stopped"
        } else {
            "done"
        };
        let at = now();
        let complete = status == "done";
        let report = create(
            &self.rows,
            &at,
            complete,
            self.total as u64,
            (!complete).then_some(status),
        )?;
        if failed {
            self.message = Some("扫描任务失败，请重试。")
        }
        self.status = status;
        self.finished_at = Some(at);
        self.current_game = None;
        self.report = Some(report);
        Ok(Some(
            json!({"taskId":self.id,"status":self.status,"task":self}),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopped_in_flight_work_is_published_once() {
        let mut task = Batch::new(2);
        let initial = task.begin("First").unwrap();
        assert_eq!(
            initial,
            json!({"taskId": task.id, "status":"running", "index":0,
                "total":2, "currentGame":"First"})
        );
        task.stop();
        let progress = task.append(
            super::super::row(&json!({"name":"First"})).unwrap(),
            Path::new("D:/First"),
        );
        assert_eq!(progress["index"], 1);
        assert_eq!(progress["dir"], "D:/First");
        assert_eq!(progress["taskId"], initial["taskId"]);
        assert_eq!(progress.get("currentGame"), Some(&Value::Null));
        assert!(task.begin("Second").is_none());
        let event = task.finish(false).unwrap().unwrap();
        assert_eq!(event["status"], "stopped");
        assert_eq!(event["taskId"], initial["taskId"]);
        assert_eq!(event["task"]["id"], initial["taskId"]);
        assert_eq!(event["task"]["rowDirs"], json!([progress["dir"]]));
        assert_eq!(event["task"]["rows"], json!([progress["row"]]));
        assert!(event["task"]["startedAt"].is_string());
        assert!(event["task"]["finishedAt"].is_string());
        assert_eq!(event["task"]["report"]["complete"], false);
        assert_eq!(event["task"]["report"]["total"], 2);
        assert_eq!(event["task"]["report"]["rows"][0], progress["row"]);
        assert!(!task.is_running(&task.id));
        assert!(task.finish(true).unwrap().is_none());
    }
}
