use neuralframe_engine::hardware;
use serde_json::{Value, json};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

static ENVIRONMENT: std::sync::LazyLock<Cache> = std::sync::LazyLock::new(Cache::default);
static HARDWARE: std::sync::LazyLock<Cache> = std::sync::LazyLock::new(Cache::default);

pub(crate) fn cached_hardware(refresh: bool) -> Value {
    HARDWARE.read(refresh, None, hardware::probe)
}

fn fresh(snapshot: &Value, ttl: u64) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    snapshot["checkedAt"]
        .as_u64()
        .and_then(|ts| now.checked_sub(ts))
        .is_some_and(|age| age < ttl)
}

// Selection changes must never block on a system inventory in another thread.
pub(super) fn cached_environment() -> Option<Value> {
    ENVIRONMENT
        .snapshot
        .try_lock()
        .ok()?
        .as_ref()
        .filter(|v| fresh(v, 60_000))
        .cloned()
}

/// Calls arrive on the blocking pool. A refresh that is already in progress
/// satisfies callers that arrived during that probe, even forced refreshes.
#[derive(Default)]
struct Cache {
    complete: AtomicU64,
    snapshot: Mutex<Option<Value>>,
}

impl Cache {
    fn read(&self, refresh: bool, ttl: Option<u64>, probe: impl FnOnce() -> Value) -> Value {
        let generation = self.complete.load(Ordering::Acquire);
        let mut stored = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(latest) = stored.as_ref() {
            let joined = generation != self.complete.load(Ordering::Acquire);
            let valid = ttl.is_none_or(|ttl| fresh(latest, ttl));
            if joined || (!refresh && valid) {
                return latest.clone();
            }
        }
        let snapshot = probe();
        *stored = Some(snapshot.clone());
        self.complete.fetch_add(1, Ordering::Release);
        snapshot
    }
}

pub(super) fn display(app: &AppHandle) -> Value {
    let Some(monitor) = app
        .get_webview_window("main")
        .and_then(|w| w.current_monitor().ok().flatten())
    else {
        return Value::Null;
    };
    let mut display = json!({});
    let size = monitor.size();
    if size.width > 0 && size.height > 0 {
        display["resolution"] = format!("{}x{}", size.width, size.height).into();
    }
    if let Some(rate) = monitor.name().and_then(|s| super::monitor_info(s)) {
        display["refreshRateHz"] = rate.into();
    }
    display
}

pub(super) fn request(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value, String> {
    let refresh = args.first().is_some_and(|v| v == true);
    let snapshot = match channel {
        "get-environment" => ENVIRONMENT.read(refresh, Some(60_000), hardware::environment),
        "enhanced-hardware" => cached_hardware(refresh),
        _ => return Err("未知的硬件操作".into()),
    };
    if channel == "get-environment" {
        let mut snapshot = snapshot;
        let browser = app.state::<crate::webview2::Runtime>();
        snapshot["webview2"] = json!({"version":browser.version,"fixed":browser.fixed});
        return Ok(snapshot);
    }
    let screen = if args.get(1).is_some_and(|v| v == false) {
        Value::Null
    } else {
        display(app)
    };
    Ok(hardware::describe(snapshot, screen))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_refresh_ttl_and_clock_regression() {
        let cache = Cache::default();
        assert_eq!(
            cache.read(false, None, || json!({"checkedAt":1}))["checkedAt"],
            1
        );
        assert_eq!(
            cache.read(false, None, || panic!("cached hardware"))["checkedAt"],
            1
        );
        assert_eq!(
            cache.read(true, None, || json!({"checkedAt":2}))["checkedAt"],
            2
        );
        assert_eq!(
            cache.read(false, Some(60_000), || json!({"checkedAt":u64::MAX}))["checkedAt"],
            u64::MAX
        );
        assert_eq!(
            cache.read(false, Some(60_000), || json!({"checkedAt":3}))["checkedAt"],
            3
        );
    }
}
