use super::plan::Plan;
use super::*;
use crate::storage::preflight;
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const EXPIRED: &str = "预览已失效或操作参数已改变，请重新预览。";
const CHANGED: &str = "游戏文件、组件来源或安装选择已变化，请重新查看预览后再应用。";
fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
struct Pending {
    id: String,
    dir: String,
    request: Value,
    signature: Value,
    blocked: bool,
    consent: Option<Value>,
    expires: u64,
}
#[derive(Default)]
pub struct Sessions {
    pending: Mutex<VecDeque<Pending>>,
    failures: Mutex<VecDeque<(String, Value)>>,
}
impl Sessions {
    pub fn clear(&self) {
        self.pending.lock().unwrap().clear();
        self.failures.lock().unwrap().clear();
    }
    pub fn invalidate(&self, dir: &Path) {
        let path = path_key(dir);
        self.pending.lock().unwrap().retain(|item| item.dir != path);
    }
    pub fn last_failure(&self, dir: &Path) -> Value {
        let id = path_key(dir);
        self.failures
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.0 == id)
            .map(|r| r.1.clone())
            .unwrap_or_default()
    }
    fn finished(&self, dir: &Path, request: &Value, result: &Value) {
        let mut failures = self.failures.lock().unwrap();
        let id = path_key(dir);
        if result["ok"] == true {
            failures.retain(|r| r.0 != id);
            return;
        }
        if rows(&result["issues"]).is_empty() && result["outcome"].is_null() {
            return;
        }
        let mut report = json!({});
        for key in ["issues", "outcome", "code"] {
            if let Some(v) = result.get(key) {
                report[key] = v.clone();
            }
        }
        if result["outcome"] == "notStarted" {
            report["phase"] = json!("preflight");
        }
        for (field, attr, fallback) in [
            ("route", "route", "requestedRoute"),
            ("api", "apiOverride", "requestedApi"),
        ] {
            if let Some(value) = request["config"][attr]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| request[fallback].as_str())
            {
                report[field] = json!(value);
            }
        }
        failures.retain(|r| r.0 != id);
        if failures.len() >= 32 {
            failures.pop_front();
        }
        failures.push_back((id, report));
    }
}

pub trait Hooks {
    fn checks(&self, dir: &Path, info: &Value) -> Result<Vec<Value>>;
    fn consent(&self, dir: &Path, risk: &Value) -> Result<bool>;
    fn grace_period(&self) {
        std::thread::sleep(Duration::from_millis(500));
    }
}
pub(super) type Work<'a> = dyn FnMut(&Value, &mut Transaction) -> Result<Value> + 'a;
pub(super) fn transaction_for(dir: &Path, kind: &str, preview: bool) -> Result<Transaction> {
    if kind == "restore" {
        Ok(Transaction::begin_restore(dir, preview)?)
    } else {
        Ok(Transaction::begin(dir, preview)?)
    }
}

impl Review {
    pub fn plan_reviewed(
        &self,
        dir: &Path,
        request: &Value,
        hooks: &impl Hooks,
        mut work: impl FnMut(&Value, &mut Transaction) -> Result<Value>,
    ) -> Result<Value> {
        check_game(dir)?;
        Ok(self.plan(dir, request, &mut work, hooks, false)?.data)
    }
    pub fn confirm_reviewed(
        &self,
        sessions: &Sessions,
        dir: &Path,
        request: &Value,
        signature: &Value,
        hooks: &impl Hooks,
        mut work: impl FnMut(&Value, &mut Transaction) -> Result<Value>,
    ) -> Result<Value> {
        check_game(dir)?;
        let mut confirm = || -> Result<Value> {
            let _owner = wuwa::lock_game(dir)?;
            let mut plan = self.recheck(dir, request, &mut work, hooks, signature)?;
            let mut folders: Vec<_> = rows(&plan.data["kitDirs"])
                .iter()
                .map(|d| path_key(path(d)))
                .filter(|f| {
                    ["wwm.exe", "yysls.exe"]
                        .iter()
                        .any(|n| Path::new(f).join(n).exists())
                })
                .collect();
            folders.sort();
            folders.dedup();
            let mut locks = vec![];
            if !folders.is_empty() {
                for folder in folders {
                    locks.push(
                        wuwa::lock_directory(Path::new(&folder))
                            .map_err(|e| rejected("errExternalOwnership", e.to_string()))?,
                    );
                }
                plan = self.recheck(dir, request, &mut work, hooks, signature)?;
            }
            self.execute(dir, request, &mut work, hooks, &plan)
        };
        let result = (confirm)().unwrap_or_else(|e| response(&e));
        sessions.finished(dir, request, &result);
        Ok(result)
    }
    pub fn run(
        &self,
        sessions: &Sessions,
        dir: &Path,
        request: &Value,
        token: &Value,
        hooks: &impl Hooks,
        mut work: impl FnMut(&Value, &mut Transaction) -> Result<Value>,
    ) -> Result<Value> {
        check_game(dir)?;
        let now = millis();
        let game = path_key(dir);
        let mut waiting = sessions.pending.lock().unwrap();
        waiting.retain(|r| r.expires >= now);
        if !token.is_null() && token != "" && token != false {
            let expired = || rejected("errPreviewExpired", EXPIRED);
            let index = waiting
                .iter()
                .position(|r| r.dir == game && token == &r.id)
                .ok_or_else(expired)?;
            let prior = waiting.remove(index).ok_or_else(expired)?;
            drop(waiting);
            if &prior.request != request {
                return Err(expired());
            }
            if prior.blocked {
                return Err(rejected(
                    "errPreviewChanged",
                    "安装前检查未通过，请解决后重新预览。",
                ));
            }
            if let Some(risk) = prior.consent {
                if !hooks.consent(dir, &risk)? {
                    return Ok(json!({"ok":false,"cancelled":true}));
                }
                if prior.expires < millis() {
                    return Err(expired());
                }
            }
            return self.confirm_reviewed(sessions, dir, request, &prior.signature, hooks, work);
        }
        drop(waiting);
        let mut plan = self.plan(dir, request, &mut work, hooks, false)?.data;
        let id = Uuid::new_v4().to_string();
        let expires = now + 10 * 60 * 1000;
        let risk = &plan["installRisk"];
        let consent =
            (!risk["antiCheat"].is_null() || !risk["opti"].is_null()).then(|| risk.clone());
        let blocked = rows(&plan["checks"]).iter().any(|c| c["level"] == "block");
        let mut waiting = sessions.pending.lock().unwrap();
        if waiting.len() >= 8 {
            waiting.pop_front();
        }
        waiting.push_back(Pending {
            id: id.clone(),
            dir: game,
            request: request.clone(),
            signature: plan["signature"].clone(),
            blocked,
            consent,
            expires,
        });
        plan["dir"] = json!(dir);
        plan["kind"] = request["kind"].clone();
        plan["token"] = json!(id);
        plan["expires"] = json!(expires);
        Ok(json!({"ok":true,"preview":plan}))
    }
    fn recheck(
        &self,
        dir: &Path,
        request: &Value,
        work: &mut Work<'_>,
        hooks: &impl Hooks,
        signature: &Value,
    ) -> Result<Plan> {
        let plan = self.plan(dir, request, work, hooks, true)?;
        let data = &plan.data;
        let ownership = rows(&data["ownershipConflicts"]);
        if !ownership.is_empty() {
            return Err(rejected(
                "errExternalOwnership",
                ownership.iter().map(text).collect::<Vec<_>>().join("\n"),
            ));
        }
        if &data["signature"] != signature {
            return Err(rejected("errPreviewChanged", CHANGED));
        }
        if !rows(&data["conflicts"]).is_empty() {
            return Err(rejected(
                "errVersionLocked",
                "版本锁定已阻止组件变更。请在组件清单中查看差异并手动解锁。",
            ));
        }
        if let Some(check) = rows(&data["checks"]).iter().find(|c| c["level"] == "block") {
            return Err(Failure(json!({"ok":false,"code":"errPrerequisite","outcome":"notStarted","checks":data["checks"],"message":check["reason"]})).into());
        }
        Ok(plan)
    }

    fn execute(
        &self,
        dir: &Path,
        request: &Value,
        work: &mut Work<'_>,
        hooks: &impl Hooks,
        plan: &Plan,
    ) -> Result<Value> {
        let data = &plan.data;
        let changes = rows(&data["rows"]);
        let kind = text(&request["kind"]);
        let mut tx = transaction_for(dir, kind, false)?;
        tx.bind_reviewed_inputs(changes, &plan.receipt, &plan.observed)?;
        if kind == "restore" {
            tx.reviewed_restore_choices = plan.restore_choices.clone();
            tx.reviewed_restore_records = plan.restore_records.clone();
        }
        let targets = if deployment_kind(kind) {
            let targets = deployment::targets(dir, changes)?;
            tx.checked_writes = preflight::check_writes(dir, &plan.targets, changes)?;
            targets
        } else {
            vec![]
        };
        tx.reviewed_fallbacks = Some(
            rows(&data["optionalDependencies"])
                .iter()
                .map(|v| text(v).to_owned())
                .collect(),
        );
        tx.reviewed_install = data["installRisk"].clone();
        let mut write = |tx: &mut Transaction| -> Result<Value> {
            let result = work(request, tx)?;
            if result["ok"] == false {
                return Err(Failure(result).into());
            }
            if !targets.is_empty() {
                hooks.grace_period();
                let (_, issues) = verify(dir, &targets, Some(tx.captured()));
                if !issues.is_empty() {
                    return Err(Failure(verification_error(issues, false)).into());
                }
            }
            tx.commit()?;
            Ok(result)
        };
        let mut result = match (write)(&mut tx) {
            Ok(result) => result,
            Err(error) => {
                let mut failure = response(&error);
                if tx.rollback_available() {
                    match tx.rollback() {
                        Ok(()) => failure["outcome"] = json!("rolledBack"),
                        Err(e) => {
                            failure["outcome"] = json!("recoveryPending");
                            failure["message"] =
                                json!(format!("{}\n{}", text(&failure["message"]), e));
                        }
                    }
                } else if tx.started() {
                    failure["outcome"] = json!("recoveryPending");
                }
                return Ok(failure);
            }
        };
        let (verified, issues) = verify(dir, &targets, None);
        if let Err(e) = self.receipts(dir, request, data, &verified, !issues.is_empty())
            && issues.is_empty()
        {
            result["recordWarning"] = json!(format!("操作完成，但组件记录未保存：{e}"));
        }
        if !issues.is_empty() {
            return Ok(verification_error(issues, true));
        }
        Ok(result)
    }

    fn receipts(
        &self,
        dir: &Path,
        request: &Value,
        plan: &Value,
        verified: &HashMap<String, Value>,
        failure: bool,
    ) -> Result<()> {
        let mut record = self.read(dir)?;
        let at = now();
        let names: HashMap<_, _> = entries(&record["receipts"])
            .map(|(rel, _)| (key(rel), rel.clone()))
            .collect();
        let changes = rows(&plan["rows"]);
        for row in changes
            .iter()
            .filter(|r| r["scope"] == "game" && r["action"] != "keep")
        {
            let rel = text(&row["rel"]);
            let id = key(rel);
            let actual = if let Some(value) = verified.get(&id) {
                value.clone()
            } else {
                disk_info(&safe(dir, rel)?)?
            };
            if let Some(prev) = names.get(&id) {
                record["receipts"].as_object_mut().unwrap().remove(prev);
            }
            if !actual.is_null() && actual["sha256"] == row["after"]["sha256"] {
                let mut receipt = actual;
                receipt["source"] = json!(
                    row["source"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("管理器")
                );
                receipt["writtenAt"] = json!(at);
                record["receipts"][rel] = receipt;
            }
        }
        let restore = request["kind"] == "restore";
        if failure {
            record.as_object_mut().unwrap().remove("lastApplied");
        } else if restore
            || changes.iter().any(|r| r["action"] != "keep")
            || !rows(&plan["externalSteps"]).is_empty()
        {
            record["lastApplied"] = json!({"at":at,"request":request,"restartRequired":!restore});
        }
        if restore {
            record["lock"] = Value::Null;
        }
        self.save(dir, &record)
    }
}
fn verify(
    dir: &Path,
    targets: &[Value],
    captured: Option<&Value>,
) -> (HashMap<String, Value>, Vec<Value>) {
    let mut verified = HashMap::new();
    let mut issues = vec![];
    for target in targets {
        let rel = text(&target["rel"]);
        let intent = captured
            .and_then(|state| {
                rows(&state["files"])
                    .iter()
                    .find(|r| key(text(&r["rel"])) == key(rel))
            })
            .and_then(|r| r["expected"].as_str());
        let result = deployment::verify_target(
            dir,
            rel,
            text(&target["expected"]),
            captured.is_none(),
            intent,
        );
        verified.insert(key(rel), result["actual"].clone());
        if let Some(issue) = result.get("issue") {
            issues.push(issue.clone());
        }
    }
    issues.sort_by(|a, b| crate::library::compare_names(text(&a["rel"]), text(&b["rel"]), false));
    (verified, issues)
}
pub(super) fn verification_error(issues: Vec<Value>, after: bool) -> Value {
    let message = if after {
        "部署已提交，复查时发现文件异常。请重新检查组件清单。"
    } else {
        "部署文件校验未通过，请检查文件占用或系统保护历史。"
    };
    let mut failure =
        json!({"ok":false,"code":"errDeploymentVerification","issues":issues,"message":message});
    if after {
        failure["outcome"] = json!("changedAfterCommit");
    }
    failure
}
