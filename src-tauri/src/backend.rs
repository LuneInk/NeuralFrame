//! Desktop-owned state. All changes to library.json are serialized and
//! made visible only after the new revision has been published successfully.
use crate::{artwork::Artwork, desktop, platform};
use anyhow::{Result, anyhow, bail};
use neuralframe_engine::{
    history::{History, known_folders},
    profile, storage,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard},
};
use tauri::{AppHandle, Emitter, Manager};

mod preferences;
mod presets;
mod software;

pub static PACKAGE: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../package.json")).expect("application metadata")
});

#[derive(Default)]
pub struct LibraryView {
    pub games: Vec<Value>,
    pub roots: Vec<Value>,
    pub generation: u64,
}

// Readers already using the catalog may finish before the next mutation.
// Only a second writer is rejected. Downloads reserve cancellation before waiting.
pub struct Reservation<'a> {
    ticket: MutexGuard<'a, ()>,
    backend: &'a Backend,
}
impl<'a> Reservation<'a> {
    pub fn start(self) -> Result<Exclusive<'a>> {
        Ok(Exclusive {
            _writer: self.backend.wait_for_writes()?,
            _ticket: self.ticket,
        })
    }
}
pub struct Exclusive<'a> {
    _writer: MutexGuard<'a, ()>,
    _ticket: MutexGuard<'a, ()>,
}
impl Drop for Exclusive<'_> {
    fn drop(&mut self) {
        crate::games::invalidate();
    }
}

pub struct Backend {
    pub profile: PathBuf,
    pub resources: PathBuf,
    pub view: Mutex<LibraryView>,
    pub history: History,
    pub access: neuralframe_engine::components::updates::access::Access,
    pub batch: neuralframe_engine::review::batch::Batch,
    pub sessions: neuralframe_engine::review::Sessions,
    pub maintenance: crate::maintenance::State,
    state: Mutex<Value>,
    pending: Mutex<()>,
    writing: Mutex<()>,
    updates: software::Updates,
    safe_graphics: bool,
}

impl Backend {
    pub fn open(profile: &Path, resources: PathBuf) -> Result<Self> {
        let state = profile::load(&profile.join("library.json")).map_err(anyhow::Error::msg)?;
        let safe_graphics = state["safeGraphics"] == true;
        let updates = software::Updates::open(profile, &resources, &state);
        Ok(Self {
            profile: profile.to_owned(),
            resources,
            state: Mutex::new(state),
            safe_graphics,
            view: Mutex::default(),
            history: History::new(profile),
            sessions: Default::default(),
            access: Default::default(),
            batch: Default::default(),
            maintenance: Default::default(),
            pending: Mutex::default(),
            writing: Mutex::default(),
            updates,
        })
    }
    pub fn stop_updates(&self) {
        self.updates.stop();
    }
    pub fn reset_settings(&self) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| anyhow!("设置读取失败"))?;
        let file = self.profile.join("library.json");
        self.access.clear(&self.profile)?;
        match std::fs::remove_file(&file) {
            Ok(()) => (),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
            Err(err) => return Err(err.into()),
        }
        *state = profile::load(&file).map_err(anyhow::Error::msg)?;
        drop(state);
        self.updates.reset();
        self.sessions.clear();
        self.batch.clear();
        self.invalidate();
        Ok(())
    }
    pub fn read<T>(&self, f: impl FnOnce(&Value) -> T) -> T {
        f(&self.state.lock().unwrap_or_else(|e| e.into_inner()))
    }
    pub fn snapshot(&self) -> Value {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn mutate<T>(&self, f: impl FnOnce(&mut Value) -> Result<T>) -> Result<T> {
        let mut state = self.state.lock().map_err(|_| anyhow!("设置读取失败"))?;
        let mut next = state.clone();
        let result = f(&mut next)?;
        if *state != next {
            self.save(&next)?;
            *state = next;
        }
        Ok(result)
    }
    fn save(&self, next: &Value) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(next)?;
        storage::atomic_write(&self.profile.join("library.json"), &bytes, true)?;
        Ok(())
    }
    pub fn reserve(&self) -> Result<Reservation<'_>> {
        self.pending
            .try_lock()
            .map(|ticket| Reservation {
                ticket,
                backend: self,
            })
            .map_err(|_| anyhow!("errJobBusy"))
    }
    pub fn exclusive(&self) -> Result<Exclusive<'_>> {
        self.reserve()?.start()
    }
    pub fn wait_for_writes(&self) -> Result<MutexGuard<'_, ()>> {
        self.writing.lock().map_err(|_| anyhow!("errJobBusy"))
    }
    pub fn busy(&self) -> bool {
        self.pending.try_lock().is_err()
    }
    pub fn invalidate(&self) {
        let mut v = self.view.lock().unwrap_or_else(|e| e.into_inner());
        v.generation = v.generation.wrapping_add(1);
        v.games.clear();
        v.roots.clear();
    }
    pub fn english(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state["lang"].as_str().is_some_and(|s| {
            s.split(['-', '_'])
                .next()
                .unwrap_or("")
                .eq_ignore_ascii_case("en")
        })
    }
}

pub struct Context<'a> {
    pub app: &'a AppHandle,
    pub backend: &'a Backend,
    pub channel: &'a str,
    pub args: &'a [Value],
    pub omitted: &'a [usize],
}
impl Context<'_> {
    pub fn arg(&self, i: usize) -> &Value {
        self.args.get(i).unwrap_or(&Value::Null)
    }
    pub fn has(&self, i: usize) -> bool {
        i < self.args.len() && !self.omitted.contains(&i)
    }
    pub fn text(&self, zh: &str, en: &str) -> String {
        if self.backend.english() { en } else { zh }.into()
    }
    pub fn emit(&self, channel: &str, value: Value) {
        let value = self.app.state::<Artwork>().present(channel, value);
        let _ = self.app.emit_to(
            "main",
            "neuralframe",
            json!({"channel":channel,"value":value}),
        );
    }
    pub fn record(&self, dir: &Path, manifest: &Value, action: &str) {
        self.save_operation(dir, manifest, action, |e| {
            self.emit(
                "job",
                json!({"code":"historySaveWarning","params":{"error":e.to_string()},"dir":dir}),
            )
        });
    }
    pub fn save_operation(
        &self,
        dir: &Path,
        manifest: &Value,
        action: &str,
        mut warn: impl FnMut(anyhow::Error),
    ) {
        use neuralframe_engine::components::path_key;
        let key = path_key(dir);
        let name = self
            .backend
            .view
            .lock()
            .unwrap()
            .games
            .iter()
            .find(|g| {
                g["dir"]
                    .as_str()
                    .is_some_and(|d| path_key(Path::new(d)) == key)
            })
            .and_then(|g| g["name"].as_str().map(str::to_owned));
        if let Err(e) = self
            .backend
            .history
            .record(dir, manifest, action, name.as_deref())
        {
            warn(e)
        }
        if matches!(
            action,
            "install" | "component-update" | "component-rollback"
        ) && let Err(e) = self.backend.mutate(|state| {
            let recent = profile::action(
                "touch",
                &[json!(dir)],
                json!({"recents":state["recents"]}),
                &Value::Null,
            )
            .map_err(anyhow::Error::msg)?;
            state["recents"] = recent["value"].clone();
            Ok(())
        }) {
            warn(e)
        }
    }
    fn dispatch(&self) -> Result<Value> {
        let (_, handle) = GROUPS
            .iter()
            .find(|(names, _)| names.contains(&self.channel))
            .ok_or_else(|| anyhow!("未知的桌面操作"))?;
        handle(self)
    }
    fn basic(&self) -> Result<Value> {
        match self.channel {
            "history" => {
                let guard = self.backend.pending.try_lock().ok();
                let folders = if guard.is_some() {
                    let games = self.backend.view.lock().unwrap().games.clone();
                    known_folders(&self.backend.snapshot(), &games)
                } else {
                    Vec::new()
                };
                Ok(self.backend.history.list(&folders))
            }
            "history-clear" => {
                let Ok(_guard) = self.backend.pending.try_lock() else {
                    return Ok(json!({"ok":false,"code":"busy"}));
                };
                Ok(match self.backend.history.clear() {
                    Ok(()) => json!({"ok":true}),
                    Err(e) => {
                        json!({"ok":false,"code":"historyClearFailed","message":e.to_string()})
                    }
                })
            }
            "preset-import" | "preset-export" => Ok(presets::dialog(
                self.app,
                self.channel,
                self.arg(0),
                self.backend.english(),
            )),
            _ => bail!("未知的桌面操作"),
        }
    }
}
type Handler = fn(&Context<'_>) -> Result<Value>;
const GROUPS: &[(&[&str], Handler)] = &[
    (
        &["history", "history-clear", "preset-import", "preset-export"],
        |ctx| ctx.basic(),
    ),
    (crate::maintenance::CHANNELS, crate::maintenance::handle),
    (crate::review::CHANNELS, crate::review::handle),
    (crate::artwork::CHANNELS, crate::artwork::handle),
    (crate::deployment::CHANNELS, crate::deployment::handle),
    (crate::games::CHANNELS, crate::games::handle),
    (crate::components::CHANNELS, crate::components::handle),
    (crate::enhanced::CHANNELS, crate::enhanced::handle),
    (profile::CHANNELS, preferences::handle),
    (software::CHANNELS, software::handle),
];
#[cfg(test)]
pub fn registered() -> impl Iterator<Item = &'static str> {
    GROUPS
        .iter()
        .flat_map(|(channels, _)| channels.iter().copied())
}
#[cfg(test)]
pub fn owners(name: &str) -> usize {
    registered().filter(|&c| c == name).count()
}
pub fn handle(
    app: &AppHandle,
    channel: &str,
    args: &[Value],
    omitted: &[usize],
) -> Result<Value, String> {
    let state = app.state::<Backend>();
    let ctx = Context {
        app,
        backend: &state,
        channel,
        args,
        omitted,
    };
    match ctx.dispatch() {
        Ok(value) => Ok(app.state::<Artwork>().present(channel, value)),
        Err(e) if e.is::<neuralframe_engine::runtime::Missing>() => Ok(e
            .downcast_ref::<neuralframe_engine::runtime::Missing>()
            .unwrap()
            .response()),
        Err(e) if e.to_string() == "errJobBusy" => Ok(
            json!({"ok":false,"code":"errJobBusy","message":ctx.text("另一项操作正在进行，请稍后重试。","Another operation is in progress. Try again shortly.")}),
        ),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_updates_are_serialized_and_rollback_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let host = Backend::open(dir.path(), dir.path().to_owned()).unwrap();
        std::thread::scope(|s| {
            for i in 0..10 {
                let b = &host;
                s.spawn(move || {
                    b.mutate(|state| {
                        state["manual"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!(format!("Game-{i}")));
                        Ok(())
                    })
                    .unwrap()
                });
            }
        });
        assert_eq!(host.snapshot()["manual"].as_array().unwrap().len(), 10);
        let error = host.mutate::<()>(|s| {
            s["bad"] = json!(true);
            bail!("rejected")
        });
        assert!(error.is_err());
        assert_eq!(
            host.snapshot(),
            profile::load(&dir.path().join("library.json")).unwrap()
        );
        let guard = host.exclusive().unwrap();
        assert!(host.busy() && host.exclusive().is_err());
        drop(guard);
        assert!(!host.busy());
    }
}
