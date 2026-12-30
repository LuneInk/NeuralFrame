//! A metadata check and a game preparation have independent cancellation
//! scopes. A destructive cancellation must also identify the current file.
use super::*;
use neuralframe_engine::{
    components::updates::{fetch, http::Network},
    download::Transfer,
    hardware::models,
    review, runtime,
};
use std::sync::{Arc, Condvar};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Check,
    Token,
    Download,
    Prepare,
}

struct Task {
    kind: Kind,
    tx: Transfer,
    phase: Mutex<Option<(String, String)>>,
    result: Mutex<Option<Value>>,
    changed: Condvar,
}
fn changed() -> Value {
    json!({"ok":false,"code":"transferChanged"})
}
impl Task {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            tx: Transfer::default(),
            phase: Mutex::default(),
            result: Mutex::default(),
            changed: Condvar::new(),
        }
    }
    fn finish_file(&self) {
        self.phase.lock().unwrap().take();
    }
    fn decorate(&self, file: &str, mut event: Value) -> Value {
        let total = event["total"].as_u64().unwrap_or_default();
        let done = total > 0 && event["loaded"].as_u64().unwrap_or_default() >= total;
        let mut phase = self.phase.lock().unwrap();
        if event["stage"] != "download" || file.is_empty() || done || self.tx.cancelled() {
            *phase = None
        } else {
            if phase.as_ref().is_none_or(|(id, _)| id != file) {
                *phase = Some((file.to_owned(), Uuid::new_v4().to_string()));
            }
            event["discardToken"] = json!(phase.as_ref().unwrap().1);
        }
        event
    }
    fn cancel(&self, options: &Value) -> Value {
        let discard = options["discard"] == true;
        let mut phase = self.phase.lock().unwrap();
        if discard
            && phase
                .as_ref()
                .is_none_or(|(_, token)| options["discardToken"] != *token)
        {
            return changed();
        }
        self.tx.cancel(discard);
        *phase = None;
        json!({"ok":true})
    }
    fn wait(&self) -> Value {
        self.changed
            .wait_while(self.result.lock().unwrap(), |r| r.is_none())
            .unwrap()
            .as_ref()
            .unwrap()
            .clone()
    }
}

#[derive(Default)]
struct Slot(Mutex<Option<Arc<Task>>>);
struct Owner<'a> {
    slot: &'a Slot,
    task: Arc<Task>,
}
impl Drop for Owner<'_> {
    fn drop(&mut self) {
        self.task.finish_file();
        let mut current = self.slot.0.lock().unwrap();
        if current.as_ref().is_some_and(|t| Arc::ptr_eq(&self.task, t)) {
            current.take();
        }
        let mut result = self.task.result.lock().unwrap();
        if result.is_none() {
            *result = Some(json!({"ok":false,"message":"组件更新已中止"}));
        }
        self.task.changed.notify_all()
    }
}
impl Slot {
    fn run(&self, kind: Kind, work: impl FnOnce(&Task) -> Result<Value>) -> Value {
        let owner = {
            let mut current = self.0.lock().unwrap();
            if let Some(task) = current.clone() {
                drop(current);
                return if task.kind == Kind::Check && kind == Kind::Check {
                    task.wait()
                } else if kind == Kind::Token {
                    json!({"ok":false,"code":"busy"})
                } else {
                    json!({"ok":false,"code":"errComponentLibrary","message":"组件更新正在进行"})
                };
            }
            let task = Arc::new(Task::new(kind));
            *current = Some(task.clone());
            Owner { slot: self, task }
        };
        let result = work(&owner.task).unwrap_or_else(|e| {
            let mut result = review::response(&e);
            if kind != Kind::Prepare && result.get("code").is_none() {
                result["code"] = json!("errComponentLibrary")
            }
            result
        });
        if kind == Kind::Check {
            *owner.task.result.lock().unwrap() = Some(result.clone())
        }
        result
    }
    fn cancel(&self, options: &Value, library: bool) -> Value {
        let guard = self.0.lock().unwrap();
        if let Some(task) = guard.as_ref() {
            return task.cancel(options);
        }
        if library && options["discard"] != true {
            json!({"ok":true})
        } else {
            changed()
        }
    }
}
#[derive(Default)]
pub(super) struct Jobs {
    library: Slot,
    preparation: Slot,
}
impl Jobs {
    pub(super) fn stop_checks(&self) {
        let current = self.library.0.lock().unwrap();
        if let Some(task) = current.as_ref().filter(|task| task.kind == Kind::Check) {
            task.tx.cancel(false);
        }
    }
}
fn label(lib: &Library, id: &str) -> Result<String> {
    let checks = patches::Index::read(&lib.profile);
    let packages = lib.packages(&checks)?;
    let status = updates::status(lib, &packages, &checks, false)?;
    let candidate = status["candidates"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["id"] == id && resolution::downloadable(c))
        .context("所选组件版本当前不可用，请重新选择。")?;
    let key = candidate["component"].as_str().unwrap_or_default();
    let name = definitions()[key]["name"].as_str().unwrap_or(key);
    let version = candidate["version"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| candidate["tag"].as_str())
        .unwrap_or_default();
    Ok(format!("{name} {version}").trim().to_owned())
}
fn prepare(ctx: &Context<'_>, task: &Task) -> Result<Value> {
    let tx = &task.tx;
    tx.check()?;
    let requested = ctx
        .arg(0)
        .as_array()
        .filter(|d| d.len() <= 24)
        .context("无效的缓存准备请求")?;
    let options = ctx.arg(1);
    let mut selected = Vec::new();
    for d in requested {
        if !selected.contains(d) {
            selected.push(d.clone())
        }
    }
    let ids = selected
        .iter()
        .filter_map(|v| v.as_str()?.strip_prefix("runtime:").map(str::to_owned))
        .collect::<Vec<_>>();
    let lib = library(ctx);
    let send = |event: Value| {
        let id = event["id"].as_str().unwrap_or_default().to_owned();
        ctx.emit("component-progress", task.decorate(&id, event))
    };
    if let Some(first) = ids.first() {
        let cache = runtime::Cache::new(&lib);
        send(json!({"stage":"prepare","name":cache.get(first)?["name"]}));
        let result = cache.prepare(&ids, tx, options, send);
        invalidate(ctx);
        task.finish_file();
        if result.is_err() && tx.cancelled() {
            return Ok(fetch::cancelled(tx));
        }
        result?;
    }
    for item in &selected {
        tx.check()?;
        let dependency = item.as_str().unwrap_or_default();
        if dependency.starts_with("runtime:") {
            continue;
        }
        let selection = if let Some(id) = dependency.strip_prefix("model:") {
            models::catalog()
                .iter()
                .find(|m| !id.is_empty() && m["downloadId"] == id)
                .map(|m| (id, m["name"].as_str().unwrap_or_default().to_owned()))
        } else if let Some(id) = dependency.strip_prefix("library:") {
            initialize(ctx)?;
            tx.check()?;
            Some((id, label(&lib, id)?))
        } else {
            None
        };
        if let Some((id, name)) = selection {
            let result = fetch::download(&lib, id, tx, options, |mut event| {
                event["name"] = json!(name);
                ctx.emit("component-progress", task.decorate(dependency, event))
            })?;
            task.finish_file();
            if result["ok"] != true {
                return Ok(result);
            }
        } else {
            send(json!({"stage":"prepare","name":item}));
            runtime::prepare_addon(&lib, dependency, tx, options, send)?;
            task.finish_file();
        }
    }
    tx.check()?;
    Ok(json!({"ok":true}))
}

pub(super) fn handle(ctx: &Context<'_>) -> Result<Value> {
    let state = ctx.app.state::<State>();
    let jobs = &state.jobs;
    let lib = library(ctx);
    Ok(match ctx.channel {
        "library-cancel" => jobs.library.cancel(ctx.arg(0), true),
        "component-cancel-prepare" => jobs.preparation.cancel(ctx.arg(0), false),
        "library-check" => jobs.library.run(Kind::Check, |task| {
            let repo = crate::backend::PACKAGE["distribution"]["releaseRepository"].as_str();
            updates::check(&lib, repo, ctx.arg(0) == true, &Network::new()?, &task.tx)
        }),
        "library-github-token" => jobs.library.run(Kind::Token, |_| {
            let value = ctx.arg(0);
            if !ctx.has(0) {
                return Ok(json!({"ok":false,"code":"invalid"}));
            }
            let result = Network::new()
                .and_then(|net| ctx.backend.access.configure(&lib.profile, value, &net));
            Ok(result.unwrap_or_else(|_| json!({"ok":false,"code":"storage"})))
        }),
        "library-download" => {
            let reservation = ctx.backend.reserve()?;
            jobs.library.run(Kind::Download, |task| {
                let _writer = reservation.start()?;
                if task.tx.cancelled() {
                    return Ok(json!({"ok":false,"cancelled":true}));
                }
                initialize(ctx)?;
                if task.tx.cancelled() {
                    return Ok(json!({"ok":false,"cancelled":true}));
                }
                let id = ctx.arg(0).as_str().unwrap_or_default();
                fetch::download(&lib, id, &task.tx, ctx.arg(1), |event| {
                    ctx.emit("library-progress", task.decorate(id, event))
                })
            })
        }
        "component-prepare" => {
            let reservation = ctx.backend.reserve()?;
            jobs.preparation.run(Kind::Prepare, |task| {
                let _writer = reservation.start()?;
                match prepare(ctx, task) {
                    Err(_) if task.tx.cancelled() => Ok(json!({"ok":false,"cancelled":true})),
                    other => other,
                }
            })
        }
        _ => bail!("未知的组件操作"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_discard_never_targets_a_new_file_or_phase() {
        let task = Task::new(Kind::Download);
        let tick = |id: &str, loaded: u64| {
            task.decorate(id,json!({"stage":"download","loaded":loaded,"total":10}))["discardToken"].clone()
        };
        let a = tick("a", 2);
        assert!(a.is_string());
        assert_eq!(tick("a", 6), a);
        let b = tick("b", 0);
        let discard = |v: Value| task.cancel(&json!({"discard":true,"discardToken":v}));
        assert_eq!(discard(a), changed());
        assert_eq!(tick("b", 10), Value::Null);
        assert_eq!(discard(b), changed());
        let c = tick("b", 1);
        task.decorate("b", json!({"stage":"verify"}));
        assert_eq!(discard(c), changed());
        assert!(!task.tx.cancelled());
        assert_eq!(discard(tick("b", 4))["ok"], true);
        assert!(task.tx.cancelled());
        assert_eq!(tick("b", 5), Value::Null);
    }
    #[test]
    fn another_owner_cannot_steal_cancellation() {
        let jobs = Jobs::default();
        let result = jobs.preparation.run(Kind::Prepare, |p| {
            assert_eq!(
                jobs.preparation.run(Kind::Prepare, |_| panic!())["ok"],
                false
            );
            let check = jobs.library.run(Kind::Check, |c| {
                jobs.preparation.cancel(&Value::Null, false);
                assert!(p.tx.cancelled());
                assert!(!c.tx.cancelled());
                Ok(json!(true))
            });
            Ok(check)
        });
        assert_eq!(result, true);
        assert_eq!(jobs.preparation.cancel(&Value::Null, false), changed());
    }
}
