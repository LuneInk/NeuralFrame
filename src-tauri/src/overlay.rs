//! Windows F8 transport. Keep the browser snapshot, decoder, and pipe on the Rust side.
pub(crate) mod preferences;
mod protocol;
mod transport;

use crate::{desktop, panel};
use anyhow::{Context, Result};
use base64::prelude::*;
use neuralframe_engine::{maintenance::overlay::builtin_ready, storage};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::NamedPipeServer,
    sync::{Notify, mpsc, watch},
    time::{Instant, MissedTickBehavior, interval},
};
use transport::{Incoming, Listener, Session};

struct Endpoint {
    path: PathBuf,
    token: String,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        if self
            .path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == 32)
            && fs::read_to_string(&self.path).is_ok_and(|t| t == self.token)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}
struct Shared {
    endpoint: Mutex<Option<Endpoint>>,
    connected: AtomicBool,
    game: AtomicBool,
    document: AtomicU32,
    sequence: AtomicU32,
    height: AtomicU32,
    repaint: Notify,
    preferences: Mutex<Value>,
    control: Mutex<Option<mpsc::Sender<Value>>>,
    shutdown: watch::Sender<bool>,
}
#[derive(Clone)]
pub struct Overlay(Arc<Shared>);

fn bridge_status(resources: &Path, listening: bool, connected: bool, game: bool) -> Value {
    // Keep reporting the original installation path even if the runtime
    // directory disappears. Recheck the add-on itself on every poll.
    let addon = resources.join("overlay/dlss5-lab-overlay.addon64");
    json!({"ok":true,"value":{"listening":listening,"connected":connected,"game":game,
        "addon":builtin_ready(&addon),"addonFile":addon}})
}

#[test]
fn bridge_preserves_the_expected_addon_path_when_the_runtime_is_missing() {
    let profile = tempfile::tempdir().unwrap();
    let resources = profile.path().join("runtime");
    let expected = resources.join("overlay/dlss5-lab-overlay.addon64");
    let status = bridge_status(&resources, true, true, false);
    assert_eq!(
        status,
        json!({"ok":true,"value":{
            "addon":false,"addonFile":expected,"listening":true,"connected":true,"game":false
        }})
    );
    assert!(!resources.exists());
}

fn panel_preferences(app: &AppHandle, value: Value) -> Value {
    let dir = desktop::profile_dir(app);
    let state: Value = fs::read(dir.join("library.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(b.strip_prefix(&[239, 187, 191]).unwrap_or(&b)).ok())
        .unwrap_or_default();
    with_display_preferences(value, &state, desktop::panel_options(app).1)
}

fn with_display_preferences(mut value: Value, state: &Value, safe_graphics: bool) -> Value {
    let lang = state["lang"]
        .as_str()
        .unwrap_or("zh")
        .split(['-', '_'])
        .next()
        .unwrap_or_default();
    value["language"] = json!(if lang.eq_ignore_ascii_case("en") {
        "en"
    } else {
        "zh"
    });
    value["safeGraphics"] = json!(safe_graphics || state["safeGraphics"] == true);
    value
}
impl Overlay {
    pub fn start(app: &AppHandle, dir: &Path) {
        let prefs = preferences::read(&dir.join("overlay-preferences.json"), true)
            .unwrap_or_else(|_| preferences::defaults());
        let safe_graphics = desktop::panel_options(app).1;
        let prefs = app
            .state::<crate::backend::Backend>()
            .read(|state| with_display_preferences(prefs, state, safe_graphics));
        let (shutdown, rx) = watch::channel(false);
        let this = Self(Arc::new(Shared {
            endpoint: Mutex::new(None),
            connected: false.into(),
            game: false.into(),
            document: 0.into(),
            sequence: 0.into(),
            height: 900.into(),
            repaint: Notify::new(),
            preferences: Mutex::new(prefs),
            control: Mutex::new(None),
            shutdown,
        }));
        app.manage(this.clone());
        let app = app.clone();
        let dir = dir.to_owned();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = this.listen(&app, &dir, rx).await {
                eprintln!("Overlay: {e}");
            }
            this.shutdown();
        });
    }
    pub fn shutdown(&self) {
        self.0.shutdown.send_replace(true);
        self.0.endpoint.lock().unwrap().take();
        self.0.control.lock().unwrap().take();
        self.0.connected.store(false, Ordering::Release);
        self.0.game.store(false, Ordering::Release);
    }
    pub fn status(&self, resources: &Path) -> Value {
        let listening = self.0.endpoint.lock().unwrap().is_some();
        bridge_status(
            resources,
            listening,
            self.0.connected.load(Ordering::Acquire),
            self.0.game.load(Ordering::Acquire),
        )
    }
    fn publish(&self, app: &AppHandle, prefs: &Value) {
        if self.0.document.load(Ordering::Acquire) != 0 {
            let _ = panel::deliver(app, "lab-overlay-preferences", prefs.clone());
            self.0.repaint.notify_one();
        }
    }
    pub fn refresh(&self, app: &AppHandle) {
        let mut prefs = self.0.preferences.lock().unwrap();
        let path = desktop::profile_dir(app).join("overlay-preferences.json");
        let current = preferences::read(&path, true).unwrap_or_else(|_| preferences::defaults());
        *prefs = panel_preferences(app, current);
        self.publish(app, &prefs);
    }
    pub fn preferences(&self, app: &AppHandle, patch: Option<&Value>) -> Value {
        let mut current = self.0.preferences.lock().unwrap();
        let path = desktop::profile_dir(app).join("overlay-preferences.json");
        let result = match patch {
            Some(p) => preferences::save(&path, p),
            None => preferences::read(&path, false),
        };
        match result {
            Ok(value) => {
                if patch.is_some() {
                    *current = panel_preferences(app, value.clone());
                    self.publish(app, &current);
                }
                json!({"ok":true,"value":value})
            }
            Err(e) if e.to_string() == preferences::DAMAGED => {
                json!({"ok":false,"code":"INVALID_OVERLAY_PREFS","error":preferences::DAMAGED})
            }
            Err(e) => json!({"ok":false,"error":e.to_string()}),
        }
    }
    pub fn event(&self, name: &str, value: Value) {
        match name {
            "ready" => {
                // The window can survive a reload while the new document has
                // lost its listeners, preferences and current game status.
                self.0.document.fetch_add(1, Ordering::Release);
            }
            "resize" => self
                .0
                .height
                .store(value.as_u64().unwrap_or(900) as u32, Ordering::Release),
            "control" => {
                if let Some(tx) = self.0.control.lock().unwrap().as_ref() {
                    let _ = tx.try_send(value);
                }
                return;
            }
            _ => (),
        }
        self.0.repaint.notify_one();
    }
    async fn listen(
        &self,
        app: &AppHandle,
        dir: &Path,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<()> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("{e}"))?;
        let token = format!("{:032x}", u128::from_le_bytes(random));
        let profile = dir
            .file_name()
            .context("Missing profile name")?
            .to_string_lossy();
        let name = format!(r"\\.\pipe\{profile}-overlay-{token}");
        let mut server = Listener::new(name)?;
        let path = dir.join("overlay-bridge.endpoint");
        {
            let mut endpoint = self.0.endpoint.lock().unwrap();
            if *shutdown.borrow() {
                return Ok(());
            }
            storage::atomic_write(&path, token.as_bytes(), true)?;
            *endpoint = Some(Endpoint { path, token });
        }
        let mut session = 0u64;
        let mut pending = None;
        loop {
            let client = if let Some(accepted) = pending.take() {
                accepted
            } else {
                tokio::select! {
                    _ = shutdown.changed()=>return Ok(()),
                    connected=server.accept()=>connected?,
                }
            };
            session += 1;
            let (control, rx) = mpsc::channel(240);
            *self.0.control.lock().unwrap() = Some(control);
            self.0.connected.store(true, Ordering::Release);
            let last_seen = Mutex::new(Instant::now());
            let mut connection =
                std::pin::pin!(self.connection(app, client, rx, session, &last_seen));
            loop {
                tokio::select! {
                    _=shutdown.changed()=>return Ok(()),
                    done=&mut connection=>{
                        if let Err(e)=done{eprintln!("Overlay session: {e}");}
                        break
                    },
                    connected=server.accept()=>{
                        let next=connected?;
                        if transport::may_take_over(*last_seen.lock().unwrap()){
                            pending=Some(next);
                            break
                        }
                    }
                }
            }
            self.0.control.lock().unwrap().take();
            self.0.game.store(false, Ordering::Release);
            self.0.connected.store(false, Ordering::Release);
            let _ = panel::deliver(app, "input", protocol::release());
            let _ = panel::deliver(app, "lab-overlay-status", Value::Null);
        }
    }
    async fn connection(
        &self,
        app: &AppHandle,
        pipe: NamedPipeServer,
        mut control: mpsc::Receiver<Value>,
        session: u64,
        last_seen: &Mutex<Instant>,
    ) -> Result<()> {
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || panel::open(&handle)).await??;
        let (mut reader, mut writer) = tokio::io::split(pipe);
        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(256);
        let mut output = std::pin::pin!(async move {
            while let Some(bytes) = rx.recv().await {
                writer.write_all(&bytes).await?;
            }
            Ok::<(), std::io::Error>(())
        });
        let mut buffer = vec![0u8; 128_000];
        let mut used = 0;
        let mut client = Session::new(session);
        let mut synced = 0;
        let mut seq = 0;
        let mut dirty = true;
        let mut timer = interval(Duration::from_millis(34));
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut repaint_at = None;
        let mut failures = 0;
        let (frames, mut images) = mpsc::channel::<Result<Vec<u8>>>(1);
        let mut capturing = false;
        loop {
            tokio::select! {
                done=&mut output=>return Ok(done?),
                _=self.0.repaint.notified()=>dirty=true,
                Some(c)=control.recv()=>{
                    if let Some(data)=client.command(&c){tx.try_send(data)?}
                }
                Some(frame)=images.recv()=>{
                    capturing=false;
                    match frame{
                        Ok(bytes)=>{tx.try_send(bytes)?;client.in_flight=Some(seq);failures=0;}
                        Err(err)=>{failures+=1;if failures>3{return Err(err)}dirty=true;}
                    }
                }
                _=timer.tick(),if dirty || repaint_at.is_some()=>{
                    let document=self.0.document.load(Ordering::Acquire);
                    if document==0{continue}
                    if synced!=document{
                        let prefs=self.0.preferences.lock().unwrap().clone();
                        panel::deliver(app,"lab-overlay-preferences",prefs)?;
                        panel::deliver(app,"lab-overlay-status",client.status.clone())?;
                        synced=document;
                    }
                    if repaint_at.is_some_and(|at|Instant::now()>=at){repaint_at=None;dirty=true;}
                    if !dirty || capturing || client.in_flight.is_some(){continue}
                    dirty=false;
                    capturing=true;
                    // The C++ texture survives a pipe reconnect. Never reuse a
                    // previous session's sequence for the next freshly painted frame.
                    seq=self.0.sequence.fetch_add(1,Ordering::Relaxed).wrapping_add(1);
                    let height=self.0.height.load(Ordering::Acquire);
                    let app=app.clone();
                    let send=frames.clone();
                    tauri::async_runtime::spawn_blocking(move||{
                        let _=send.try_send(frame(&app,height,seq));
                    });
                }
                read=reader.read(&mut buffer[used..])=>{
                    let count=read?;
                    if count==0{return Ok(())}
                    *last_seen.lock().unwrap()=Instant::now();
                    used+=count;
                    let mut offset=0;
                    while let Some((size,event))=client.read(&buffer[offset..used])? {
                        offset+=size;
                        match event {
                            Incoming::Status=>{
                                self.0.game.store(true,Ordering::Release);
                                if synced!=0{panel::deliver(app,"lab-overlay-status",client.status.clone())?}
                                dirty=true;
                            }
                            Incoming::Hello(reply)=>tx.try_send(reply)?,
                            Incoming::None=>(),
                            Incoming::Events(events)=>if self.0.document.load(Ordering::Acquire)!=0{
                                for e in events{panel::deliver(app,"input",e)?;}
                                dirty=true;
                                repaint_at=Some(Instant::now()+Duration::from_millis(200));
                            }
                        }
                    }
                    buffer.copy_within(offset..used,0);
                    used-=offset;
                }
            }
        }
    }
}
fn frame(app: &AppHandle, height: u32, seq: u32) -> Result<Vec<u8>> {
    let png = panel::capture(app, json!({"height":height}))?;
    let decoded = BASE64_STANDARD.decode(png.as_str().context("No panel image")?)?;
    Ok(neuralframe_engine::panel::packet(&decoded, seq)?)
}
