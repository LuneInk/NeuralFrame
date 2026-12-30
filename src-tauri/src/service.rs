//! The renderer contract is the only public entry into the native backend.
//! A request remains live while a blocking worker is running, including a
//! transaction rollback after its requesting window has asked to close.
use anyhow::{Context, Result, bail};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, LazyLock, Mutex},
};

const PRELOAD: &str = include_str!("../../preload.js");
const MAX_PENDING: usize = 128;
// A Vite origin is only valid for an explicitly supervised debug session.
// No release build or normal custom-protocol build accepts a loopback page.
fn dev_origin() -> Option<&'static str> {
    #[cfg(all(
        debug_assertions,
        feature = "dev-server",
        not(feature = "custom-protocol")
    ))]
    if std::env::var_os("NEURALFRAME_DEV_UI").as_deref() == Some(std::ffi::OsStr::new("1")) {
        return Some("http://127.0.0.1:5173");
    }
    None
}
pub fn trusted(url: &url::Url) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let native = matches!(
        (url.scheme(), url.host_str()),
        ("http" | "https", Some("tauri.localhost")) | ("tauri", Some("localhost"))
    ) && url.port().is_none();
    native || dev_origin().is_some_and(|allowed| url.origin().ascii_serialization() == allowed)
}
pub fn bridge_script(invoke_key: &str) -> String {
    // Keep the per-process credential in the main frame's initialization
    // closure, never on window.lab, in the document, or in the panel script.
    format!(
        "(() => {{\nconst devOrigin = {};\nconst invokeKey = {};\n{}\n{}\n}})();",
        serde_json::to_string(&dev_origin()).unwrap(),
        serde_json::to_string(invoke_key).unwrap(),
        PRELOAD,
        include_str!("bridge.js")
    )
}
static COMMANDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    PRELOAD
        .split("ipcRenderer.invoke('")
        .skip(1)
        .filter_map(|part| part.split_once('\'').map(|pair| pair.0))
        .collect()
});
pub fn resources() -> Result<PathBuf> {
    let runtime = std::env::current_exe()?
        .parent()
        .context("Application directory not found")?
        .join("runtime");
    if runtime.is_dir() {
        Ok(runtime)
    } else if cfg!(debug_assertions) {
        Ok(Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("dist/native-dev"))
    } else {
        bail!("缺少 runtime 目录，请解压完整的 NeuralFrame 安装包。")
    }
}

#[derive(Default)]
struct Count {
    pending: usize,
    closing: bool,
}
#[derive(Default)]
struct Lifecycle {
    count: Mutex<Count>,
    drained: Condvar,
}
#[derive(Clone, Default)]
pub struct Requests(Arc<Lifecycle>);
pub struct Pending(Arc<Lifecycle>);
impl Drop for Pending {
    fn drop(&mut self) {
        let mut count = self.0.count.lock().unwrap();
        count.pending -= 1;
        if count.pending == 0 {
            self.0.drained.notify_all()
        }
    }
}
impl Requests {
    pub fn begin(&self, channel: &str) -> Result<Pending, String> {
        if !COMMANDS.contains(channel) {
            return Err("未知的桌面操作".into());
        }
        let mut count = self.0.count.lock().unwrap();
        let cancel = matches!(
            channel,
            "library-cancel" | "component-cancel-prepare" | "update-cancel-download"
        );
        if count.closing && (!cancel || count.pending == 0) {
            return Err("正在退出".into());
        }
        if count.pending >= MAX_PENDING && !cancel {
            return Err("操作过多，请稍后重试".into());
        }
        count.pending += 1;
        Ok(Pending(self.0.clone()))
    }
    pub fn close(&self) -> bool {
        let mut count = self.0.count.lock().unwrap();
        !std::mem::replace(&mut count.closing, true)
    }
    pub fn drain(&self) {
        let guard = self.0.count.lock().unwrap();
        drop(self.0.drained.wait_while(guard, |c| c.pending > 0).unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_allow_list_does_not_grant_remote_navigation_or_alternate_ports() {
        for address in [
            "https://tauri.localhost:7777",
            "http://tauri.localhost.example",
            "https://name@tauri.localhost",
            "http://example.com",
            "http://localhost:5173",
            "http://127.0.0.1:5174",
        ] {
            assert!(!trusted(&url::Url::parse(address).unwrap()), "{address}");
        }
        assert!(trusted(
            &url::Url::parse("http://tauri.localhost/index.html").unwrap()
        ));
        assert_eq!(
            trusted(&url::Url::parse("http://127.0.0.1:5173").unwrap()),
            dev_origin().is_some()
        );
    }
    #[test]
    fn shutdown_waits_for_an_accepted_worker_and_rejects_new_writes() {
        let host = Requests::default();
        let worker = host.begin("install").unwrap();
        assert!(host.begin("host").is_err() && host.begin("openPath").is_err());
        assert!(host.close() && !host.close());
        assert!(host.begin("restore").is_err());
        assert!(host.begin("library-cancel").is_ok());
        let child = host.clone();
        let thread = std::thread::spawn(move || child.drain());
        assert!(!thread.is_finished());
        drop(worker);
        thread.join().unwrap();
        assert!(host.begin("library-cancel").is_err());
    }
    #[cfg(windows)]
    #[test]
    fn every_preload_action_has_exactly_one_native_owner() {
        let mut claimed = HashSet::new();
        for &key in COMMANDS.iter() {
            let matches = usize::from(key == "window")
                + usize::from(crate::commands::supports(key))
                + crate::backend::owners(key);
            assert_eq!(matches, 1, "{key} has {matches} routes");
            claimed.insert(key);
        }
        assert_eq!(claimed.len(), 117, "Check for changes to preload.js");
        for key in crate::backend::registered() {
            assert!(claimed.contains(key), "unexpected Rust handler {key}")
        }
    }
}
