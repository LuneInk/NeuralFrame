//! ZIP and development builds stay manual. Native Windows installers use a
//! disjoint release name, so an Electron update can never cross the boundary.
use super::*;
use crate::service::Requests;
use neuralframe_engine::{
    components::{read_json, updates::http::Network},
    download::Transfer,
    software::{Catalog, Edition, Folders, Release, lookup},
};
use std::{
    process::Command,
    sync::{Arc, Condvar, OnceLock},
    time::Duration,
};

pub const CHANNELS: &[&str] = &[
    "update-check",
    "update-background",
    "update-cancel-download",
    "update-download",
    "update-apply",
    "update-rollback",
];
const BUSY: &str = "软件更新操作正在进行";
const MISSING: &str = "更新文件缺失或校验失败，请重新下载";

fn current() -> &'static str {
    PACKAGE["version"].as_str().unwrap_or_default()
}

struct Job {
    release: Release,
    tx: Transfer,
    background: bool,
    result: OnceLock<Value>,
}
#[derive(Default)]
struct State {
    catalog: Option<Catalog>,
    check: Option<Arc<Transfer>>,
    retry_at: i64,
    job: Option<Arc<Job>>,
    progress: Option<Value>,
    applying: bool,
    enabled: bool,
    closing: bool,
}
impl State {
    fn snapshot(&self) -> Value {
        let mut v = self
            .catalog
            .as_ref()
            .map(|c| c.answer.clone())
            .unwrap_or_else(|| json!({"current":current(),"latest":null,"newer":false}));
        v["downloading"] = json!(self.job.is_some());
        v["backgroundUpdates"] = json!(self.enabled);
        v["backgroundTransfer"] = json!(self.job.as_ref().is_some_and(|job| job.background));
        if let Some(p) = &self.progress {
            v["progress"] = p.clone()
        }
        v
    }
    fn disable(&mut self) {
        self.enabled = false;
        if let Some(job) = &self.job
            && job.background
        {
            job.tx.cancel(false)
        }
        if let Some(ref mut c) = self.catalog {
            c.answer.as_object_mut().unwrap().remove("downloadMessage");
        }
    }
    fn begin(&mut self, background: bool) -> Result<Option<Arc<Job>>> {
        if self.closing {
            bail!("正在退出软件。")
        }
        if self.job.is_some() || self.applying || self.check.is_some() {
            bail!(BUSY)
        }
        let Some(catalog) = self.catalog.as_mut() else {
            bail!("没有可下载的软件更新")
        };
        let Some(release) = catalog.release.clone() else {
            bail!(
                "{}",
                catalog.answer["updateMessage"]
                    .as_str()
                    .unwrap_or("没有可下载的软件更新")
            )
        };
        if catalog.answer["staged"] == true {
            return Ok(None);
        }
        let job = Arc::new(Job {
            release,
            tx: Transfer::default(),
            background,
            result: OnceLock::new(),
        });
        self.job = Some(job.clone());
        self.progress = Some(json!({"received":0,"total":job.release.total()}));
        catalog
            .answer
            .as_object_mut()
            .unwrap()
            .remove("downloadMessage");
        Ok(Some(job))
    }
    fn finish(&mut self, job: &Job, result: Result<()>) -> Value {
        self.job = None;
        self.progress = None;
        let mut message = None;
        if let Some(c) = &mut self.catalog {
            match result {
                Ok(()) => {
                    c.answer["staged"] = json!(true);
                    c.answer["prefetched"] = json!(job.background);
                }
                Err(err) => {
                    let text = if job.tx.cancelled() {
                        "已取消下载。".into()
                    } else {
                        err.to_string()
                    };
                    if job.background && !job.tx.cancelled() {
                        c.answer["downloadMessage"] = json!(text)
                    }
                    message = Some(text)
                }
            }
        }
        let mut value = self.snapshot();
        value["ok"] = json!(message.is_none());
        if let Some(text) = message {
            value["message"] = json!(text)
        }
        let _ = job.result.set(value.clone());
        value
    }
}

pub struct Updates {
    edition: Edition,
    repository: Option<&'static str>,
    folders: Option<Folders>,
    state: Mutex<State>,
    changed: Condvar,
}
fn native_channel(metadata: &Value, package: &Value) -> bool {
    metadata["backend"] == "rust"
        && metadata["desktop"] == "tauri"
        && metadata["target"] == "windows-x64"
        && metadata["updates"] == "windows-native"
        && metadata["version"] == package["version"]
        && package["distribution"]["channel"] == "independent"
        && package["version"]
            .as_str()
            .is_some_and(|v| !v.contains('-'))
}
impl Updates {
    pub fn open(profile: &Path, resources: &Path, preferences: &Value) -> Self {
        let edition = if ["PORTABLE_EXECUTABLE_DIR", "PORTABLE_EXECUTABLE_FILE"]
            .iter()
            .any(|k| std::env::var_os(k).is_some_and(|s| !s.is_empty()))
        {
            Edition::Portable
        } else {
            Edition::Setup
        };
        let metadata = read_json(&resources.join("build.json"), Value::Null).unwrap_or_default();
        let online = !cfg!(debug_assertions)
            && std::env::var_os("NEURALFRAME_DISABLE_APP_UPDATES").as_deref()
                != Some(std::ffi::OsStr::new("1"))
            && native_channel(&metadata, &PACKAGE);
        let repository = PACKAGE["distribution"]["releaseRepository"]
            .as_str()
            .filter(|s| online && !s.is_empty());
        Self {
            edition,
            repository,
            folders: dirs::download_dir().map(|path| Folders::new(profile, &path)),
            state: Mutex::new(State {
                enabled: repository.is_some() && preferences["backgroundUpdates"] == true,
                ..State::default()
            }),
            changed: Condvar::new(),
        }
    }
    pub fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        state.closing = true;
        if let Some(c) = &state.check {
            c.cancel(false)
        }
        if let Some(job) = &state.job {
            job.tx.cancel(false)
        }
    }
    pub fn reset(&self) {
        let mut state = self.state.lock().unwrap();
        state.disable();
        if self.repository.is_none() {
            state.catalog = None
        }
    }
    fn prefetch(&self, app: &AppHandle, state: &mut State) {
        if !state.enabled || self.folders.is_none() || state.closing || state.job.is_some() {
            return;
        }
        let Ok(ticket) = app.state::<Requests>().begin("update-download") else {
            return;
        };
        let Ok(Some(job)) = state.begin(true) else {
            return;
        };
        let app = app.clone();
        let snapshot = state.snapshot();
        notify(&app, "update-state", snapshot);
        tauri::async_runtime::spawn_blocking(move || {
            let _ticket = ticket;
            app.state::<Backend>().updates.download(&app, &job);
        });
    }
    fn check(&self, ctx: &Context<'_>, repo: &str) -> Value {
        let mut state = self.state.lock().unwrap();
        if let Some(active) = state.check.clone() {
            return self
                .changed
                .wait_while(state, |s| {
                    s.check.as_ref().is_some_and(|c| Arc::ptr_eq(c, &active))
                })
                .unwrap()
                .snapshot();
        }
        if state.closing
            || state.applying
            || state.job.is_some()
            || (ctx.arg(0) != true && state.catalog.is_some())
        {
            return state.snapshot();
        }
        let tx = Arc::new(Transfer::default());
        state.check = Some(tx.clone());
        let mut retry = state.retry_at;
        drop(state);
        let mut catalog = match Network::new() {
            Ok(http) => lookup(current(), repo, self.edition, &http, &tx, &mut retry),
            Err(_) => Catalog::empty(current(), self.edition),
        };
        if let Some(folders) = &self.folders {
            if let Some(release) = &catalog.release {
                let staged = folders.staged(release).unwrap_or_default();
                catalog.answer["staged"] = json!(staged.is_some());
                if staged == Some(true) {
                    catalog.answer["prefetched"] = json!(true)
                }
            }
            folders.sweep(catalog.release.as_ref().map(Release::sha256));
        } else if catalog.release.take().is_some() {
            catalog.answer["canInstall"] = json!(false);
            catalog.answer["updateMessage"] = json!("下载目录不可用。");
        }
        let mut state = self.state.lock().unwrap();
        state.retry_at = retry;
        state.catalog = Some(catalog);
        state.check = None;
        self.prefetch(ctx.app, &mut state);
        self.changed.notify_all();
        state.snapshot()
    }
    fn download(&self, app: &AppHandle, job: &Job) -> Value {
        let result = std::thread::scope(|scope| {
            let (done, rx) = std::sync::mpsc::channel();
            scope.spawn(move || {
                if matches!(
                    rx.recv_timeout(Duration::from_secs(30 * 60)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    job.tx.cancel(false);
                }
            });
            let result = self
                .folders
                .as_ref()
                .ok_or_else(|| anyhow!("下载目录不可用。"))
                .and_then(|folders| {
                    folders.download(&job.release, job.background, &job.tx, |event| {
                        self.state.lock().unwrap().progress = Some(event.clone());
                        notify(app, "update-progress", event);
                    })
                });
            let _ = done.send(());
            result
        });
        let mut state = self.state.lock().unwrap();
        let result = state.finish(job, result);
        self.changed.notify_all();
        let snapshot = state.snapshot();
        drop(state);
        notify(app, "update-state", snapshot);
        result
    }
    fn request_download(&self, app: &AppHandle) -> Value {
        let mut state = self.state.lock().unwrap();
        if let Some(active) = state.job.clone() {
            let _guard = self
                .changed
                .wait_while(state, |_| active.result.get().is_none())
                .unwrap();
            return active.result.get().unwrap().clone();
        }
        let job = match state.begin(false) {
            Ok(Some(job)) => job,
            res => {
                let mut v = state.snapshot();
                v["ok"] = json!(res.is_ok());
                if let Err(e) = res {
                    v["message"] = json!(e.to_string())
                }
                return v;
            }
        };
        let snapshot = state.snapshot();
        drop(state);
        notify(app, "update-state", snapshot);
        self.download(app, &job)
    }
    fn apply(&self, ctx: &Context<'_>) -> Result<()> {
        let _writer = ctx.backend.exclusive()?;
        let mut state = self.state.lock().unwrap();
        if state.applying || state.job.is_some() || state.check.is_some() || state.closing {
            bail!(BUSY)
        }
        let Some(c) = state
            .catalog
            .as_ref()
            .filter(|c| c.answer["staged"] == true)
        else {
            bail!(MISSING)
        };
        let release = c.release.clone().ok_or_else(|| anyhow!(MISSING))?;
        let private = c.answer["prefetched"] == true;
        let folders = self
            .folders
            .as_ref()
            .ok_or_else(|| anyhow!("下载目录不可用。"))?;
        state.applying = true;
        drop(state);
        let mut verified = false;
        let result = folders.open(&release, private, |path| {
            verified = true;
            if self.edition == Edition::Portable {
                let system = std::env::var_os("SystemRoot")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .ok_or_else(|| anyhow!("Windows 目录不可用"))?;
                Command::new(system.join("explorer.exe"))
                    .arg("/select,")
                    .arg(path)
                    .spawn()?;
            } else {
                Command::new(path).spawn()?;
            }
            Ok(())
        });
        let mut state = self.state.lock().unwrap();
        state.applying = false;
        if let Some(c) = &mut state.catalog {
            if verified {
                c.answer["prefetched"] = json!(false)
            } else if folders.staged(&release).ok().flatten().is_none() {
                c.answer["staged"] = json!(false);
                c.answer["prefetched"] = json!(false);
            }
        }
        let snapshot = state.snapshot();
        drop(state);
        notify(ctx.app, "update-state", snapshot);
        result
    }
}
fn notify(app: &AppHandle, channel: &str, value: Value) {
    let _ = app.emit_to(
        "main",
        "neuralframe",
        json!({"channel":channel,"value":value}),
    );
}
pub fn handle(ctx: &Context<'_>) -> Result<Value> {
    let updates = &ctx.backend.updates;
    if ctx.channel == "update-background" {
        let enabled = ctx
            .arg(0)
            .as_bool()
            .ok_or_else(|| anyhow!("更新偏好无效。"))?;
        if enabled && updates.repository.is_none() {
            bail!(manual_message(ctx))
        }
        let mut state = updates.state.lock().unwrap();
        ctx.backend
            .mutate(|s| {
                s["backgroundUpdates"] = json!(enabled);
                Ok(())
            })
            .map_err(|_| anyhow!("设置保存失败"))?;
        if enabled {
            state.enabled = true;
            updates.prefetch(ctx.app, &mut state);
        } else {
            state.disable()
        }
        return Ok(state.snapshot());
    }
    let Some(repo) = updates.repository else {
        return Ok(manual(ctx, updates));
    };
    Ok(match ctx.channel {
        "update-check" => updates.check(ctx, repo),
        "update-download" => updates.request_download(ctx.app),
        "update-cancel-download" => {
            if let Some(job) = &updates.state.lock().unwrap().job {
                job.tx.cancel(false)
            }
            Value::Null
        }
        "update-apply" => match updates.apply(ctx) {
            Ok(()) => json!({"ok":true}),
            Err(e) => json!({"ok":false,"message":e.to_string()}),
        },
        _ => json!({"ok":false,"message":"仅 Linux AppImage 支持回滚软件更新。"}),
    })
}

fn preview_build(package: &Value) -> bool {
    package["distribution"]["channel"] == "preview"
        || package["version"].as_str().is_some_and(|v| v.contains('-'))
}

fn manual_message(ctx: &Context<'_>) -> String {
    if preview_build(&PACKAGE) {
        ctx.text(
            "预览版请从原分发渠道手动获取更新。",
            "Get preview updates manually from the original distribution channel.",
        )
    } else {
        ctx.text(
            "请从原分发渠道手动获取此版本的更新。",
            "Get updates for this build manually from the original distribution channel.",
        )
    }
}
fn manual(ctx: &Context<'_>, updates: &Updates) -> Value {
    let message = manual_message(ctx);
    match ctx.channel {
        "update-apply" | "update-rollback" => return json!({"ok":false,"message":message}),
        "update-cancel-download" => return Value::Null,
        _ => (),
    }
    let mut state = updates.state.lock().unwrap();
    if ctx.channel == "update-check" {
        let mut catalog = Catalog::empty(current(), updates.edition);
        catalog.answer["channel"] = if preview_build(&PACKAGE) {
            json!("preview")
        } else {
            PACKAGE["distribution"]["channel"].clone()
        };
        catalog.answer["status"] = json!("manual");
        catalog.answer["message"] = json!(message);
        state.catalog = Some(catalog);
    }
    let mut result = state.snapshot();
    if ctx.channel == "update-download" {
        result["ok"] = json!(false);
        result["message"] = json!(message)
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuralframe_engine::components::updates::http::{Http, Reply, Request};
    struct Server;
    impl Http for Server {
        fn send(&self, request: Request, token: Option<&str>, _: &Transfer) -> Result<Reply> {
            assert!(token.is_none());
            let name = "NeuralFrame-0.4.0-Native-Portable-x64.exe";
            Ok(Reply {
                url: request.url,
                code: 200,
                headers: Default::default(),
                body: serde_json::to_vec(&json!({
                    "tag_name":"v0.4.0","assets":[{"name":name,"size":420,
                    "browser_download_url":format!("https://github.com/test/project/releases/download/v0.4.0/{name}"),"digest":format!("sha256:{}","a".repeat(64))}]
                }))?,
            })
        }
    }
    fn state() -> State {
        let catalog = lookup(
            "0.2.0",
            "test/project",
            Edition::Portable,
            &Server,
            &Transfer::default(),
            &mut 0,
        );
        State {
            enabled: true,
            catalog: Some(catalog),
            ..Default::default()
        }
    }
    #[test]
    fn zip_and_offline_installer_builds_keep_their_real_channel() {
        let mut package = json!({"version":"0.2.0","distribution":{"channel":"independent"}});
        assert!(!preview_build(&package));
        package["version"] = json!("0.2.1-preview.1");
        assert!(preview_build(&package));
        package["version"] = json!("0.2.1");
        package["distribution"]["channel"] = json!("preview");
        assert!(preview_build(&package));
    }
    #[test]
    fn stable_installer_metadata_is_required_for_online_checks() {
        let metadata = json!({"backend":"rust","desktop":"tauri","target":"windows-x64","updates":"windows-native","version":"0.2.0"});
        let pkg = json!({"version":"0.2.0","distribution":{"channel":"independent"}});
        assert!(native_channel(&metadata, &pkg));
        for (key, value) in [
            ("updates", "manual"),
            ("backend", "electron"),
            ("target", "linux-x64"),
            ("version", "0.1.9"),
        ] {
            let mut other = metadata.clone();
            other[key] = json!(value);
            assert!(!native_channel(&other, &pkg))
        }
        let mut preview = pkg;
        preview["distribution"]["channel"] = json!("preview");
        assert!(!native_channel(&metadata, &preview))
    }
    #[test]
    fn duplicate_download_and_enable_changes_leave_only_one_active_writer() {
        let mut state = state();
        let active = state.begin(true).unwrap().unwrap();
        let before = state.snapshot();
        assert_eq!(before["progress"]["total"], 420);
        assert_eq!(before["backgroundTransfer"], true);
        assert!(state.begin(false).is_err());
        state.disable();
        assert!(active.tx.cancelled());
        let answer = state.finish(&active, Err(anyhow!("cancelled")));
        assert_eq!(answer["ok"], false);
        assert_eq!(answer["downloading"], false);
        assert!(answer.get("downloadMessage").is_none());
        assert_eq!(active.result.get(), Some(&answer));
        let foreground = state.begin(false).unwrap().unwrap();
        state.disable();
        assert!(!foreground.tx.cancelled());
        let done = state.finish(&foreground, Ok(()));
        assert_eq!(done["staged"], true);
        assert_eq!(done["prefetched"], false);
        assert!(state.begin(false).unwrap().is_none());
    }
    #[test]
    fn failed_prefetch_is_visible_until_the_user_disables_it_or_retries() {
        let mut state = state();
        let task = state.begin(true).unwrap().unwrap();
        let result = state.finish(&task, Err(anyhow!("offline")));
        assert_eq!(result["downloadMessage"], "offline");
        assert!(result.get("progress").is_none());
        state.disable();
        assert!(state.snapshot().get("downloadMessage").is_none());
        state.closing = true;
        assert!(state.begin(false).is_err())
    }
}
