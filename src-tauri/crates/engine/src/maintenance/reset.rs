//! Bulk restore tickets never expose signed plans or source paths beyond
//! the listed game directories. Progress and warnings are per deployment.
use super::*;
use crate::components::path_key;
use anyhow::{Result, bail, ensure};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

struct Preview {
    token: String,
    expires: Instant,
    rows: Vec<Row>,
}
struct Row {
    info: Value,
    target: Value,
    signature: Value,
}

#[derive(Default)]
pub struct Reset(Mutex<Option<Preview>>);
impl Reset {
    pub fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
    pub fn preview(
        &self,
        discover: impl FnOnce() -> Result<Vec<Value>>,
        mut review: impl FnMut(&Value) -> Result<Value>,
    ) -> Result<Value> {
        self.clear();
        let mut rows = vec![];
        let mut games = vec![];
        for target in discover()? {
            let mut info = json!({"dir":target["dir"],"name":target["name"]});
            let plan = (|| -> Result<Value> {
                if target["gameFiles"] == true {
                    ensure!(
                        locations::has_backup(path(&target["dir"]))?,
                        "找不到游戏目录或还原备份"
                    );
                }
                let plan = review(&target)?;
                let conflicts = items(&plan["conflicts"]);
                if !conflicts.is_empty() {
                    bail!(
                        "{}",
                        conflicts.iter().map(text).collect::<Vec<_>>().join("\n")
                    )
                }
                Ok(plan)
            })();
            let signature = match plan {
                Ok(plan) => {
                    info["files"] = json!(
                        items(&plan["rows"])
                            .iter()
                            .filter(|r| r["action"] != "keep" && r["scope"] == "game")
                            .count()
                    );
                    plan["signature"].clone()
                }
                Err(err) => {
                    info["error"] = json!(err.to_string());
                    Value::Null
                }
            };
            games.push(info.clone());
            rows.push(Row {
                info,
                target,
                signature,
            });
        }
        let token = Uuid::new_v4().to_string();
        let response = json!({"ok":true,"token":token,"games":games});
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Preview {
            token,
            rows,
            expires: Instant::now() + Duration::from_secs(600),
        });
        Ok(response)
    }
    pub fn apply(
        &self,
        token: &Value,
        discover: impl FnOnce() -> Result<Vec<Value>>,
        mut progress: impl FnMut(Value),
        mut restore: impl FnMut(&Value, &Value) -> Result<Value>,
    ) -> Value {
        let pending = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_if(|plan| *token == plan.token && plan.expires >= Instant::now());
        let Some(pending) = pending else {
            return json!({"ok":false,"message":"还原预览已失效，请重新检查。"});
        };
        let mut results = vec![];
        let mut indices = HashMap::new();
        let total = pending.rows.len();
        for (index, row) in pending.rows.into_iter().enumerate() {
            let mut result = json!({"dir":row.info["dir"],"name":row.info["name"]});
            progress(json!({"dir":row.info["dir"],"index":index+1,"total":total}));
            if let Some(error) = row.info.get("error") {
                result["error"] = error.clone();
            } else {
                match restore(&row.target, &row.signature) {
                    Ok(r) if r["ok"] == true => {
                        result["restored"] = json!(true);
                        if let Some(warning) = r.get("recordWarning") {
                            result["warning"] = warning.clone();
                        }
                    }
                    Ok(r) => {
                        result["error"] = json!(
                            r["message"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .or_else(|| r["code"].as_str())
                                .unwrap_or("还原失败")
                        )
                    }
                    Err(e) => result["error"] = json!(e.to_string()),
                }
            }
            indices.insert(path_key(path(&result["dir"])), index);
            results.push(result);
        }
        let current = match discover() {
            Ok(current) => current,
            Err(err) => return json!({"ok":false,"games":results,"message":err.to_string()}),
        };
        for game in current {
            if let Some(i) = indices.get(&path_key(path(&game["dir"]))) {
                let row = &mut results[*i];
                if row["restored"] == true && !has_warning(row) {
                    row["warning"] = json!("还有部署记录需要核实，请重新检查。");
                }
            } else {
                results.push(json!({"dir":game["dir"],"name":game["name"],"error":"发现预览之外的部署，请重新检查。"}));
            }
        }
        let ok = results
            .iter()
            .all(|r| r["restored"] == true && !has_warning(r));
        if ok {
            json!({"ok":true,"games":results})
        } else {
            json!({"ok":false,"games":results,"message":"部分游戏需要处理，已保留缓存和管理器设置。"})
        }
    }
}
fn has_warning(row: &Value) -> bool {
    !row["warning"].is_null() && row["warning"] != false && row["warning"] != ""
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plans_hide_signatures_reject_stale_tickets_and_report_new_deployments() -> Result<()> {
        let queue = Reset::default();
        let dir = tempfile::tempdir()?;
        let game =
            json!({"dir":dir.path(),"name":"Panel","gameFiles":false,"overlays":[{"id":"test"}]});
        let preview = || {
            queue.preview(||Ok(vec![game.clone()]),|_|Ok(json!({"signature":"signature","conflicts":[],"rows":[
            {"scope":"game","action":"keep"},{"scope":"game","action":"remove"},{"scope":"profile","action":"remove"}]})))
        };
        let stale = preview()?;
        let current = preview()?;
        assert_eq!(
            current["games"][0],
            json!({"dir":dir.path(),"name":"Panel","files":1})
        );
        for token in [&stale["token"], &Value::Null] {
            let response = queue.apply(
                token,
                || unreachable!(),
                |_| unreachable!(),
                |_, _| unreachable!(),
            );
            assert_eq!(response["ok"], false);
        }
        let mut events = vec![];
        let result = queue.apply(
            &current["token"],
            || {
                Ok(vec![
                    game.clone(),
                    json!({"dir":dir.path().join("new"),"name":"Other"}),
                ])
            },
            |v| events.push(v),
            |target, sig| {
                assert_eq!(target, &game);
                assert_eq!(sig, "signature");
                Ok(json!({"ok":true}))
            },
        );
        assert_eq!(events, vec![json!({"dir":dir.path(),"index":1,"total":1})]);
        assert_eq!(result["ok"], false);
        assert!(
            result["games"][0]["warning"].is_string() && result["games"][1]["error"].is_string()
        );
        let replay = queue.apply(
            &current["token"],
            || unreachable!(),
            |_| unreachable!(),
            |_, _| unreachable!(),
        );
        assert_eq!(replay["ok"], false);
        Ok(())
    }
    #[test]
    fn inaccessible_backups_do_not_prevent_independent_restores() -> Result<()> {
        let pending = Reset::default();
        let dir = tempfile::tempdir()?;
        let games = vec![
            json!({"dir":dir.path().join("offline"),"gameFiles":true}),
            json!({"dir":dir.path(),"gameFiles":false}),
        ];
        let p = pending.preview(
            || Ok(games),
            |row| {
                assert_eq!(row["gameFiles"], false);
                Ok(json!({"signature":"s"}))
            },
        )?;
        let result = pending.apply(
            &p["token"],
            || Ok(vec![]),
            |_| {},
            |_, _| Ok(json!({"ok":true})),
        );
        assert_eq!(result["ok"], false);
        assert_eq!(result["games"][0]["error"], "找不到游戏目录或还原备份");
        assert_eq!(result["games"][1]["restored"], true);
        Ok(())
    }
}
