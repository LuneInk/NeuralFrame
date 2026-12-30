use crate::{
    platform,
    service::{Requests, bridge_script},
};
use anyhow::{Context, Result, bail};
use neuralframe_engine::storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{
    AppHandle, DragDropEvent, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    webview::NewWindowResponse,
};

#[derive(Deserialize)]
pub struct Labels {
    show: String,
    quit: String,
}

const MIN_WIDTH: f64 = 960.;
const MIN_HEIGHT: f64 = 640.;
const DEFAULT_WIDTH: f64 = 1440.;
const DEFAULT_HEIGHT: f64 = 900.;

#[derive(Default, Copy, Clone, Serialize, Deserialize)]
struct Geometry {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
    #[serde(default)]
    scale: Option<f64>,
}

impl Geometry {
    fn overlap(&self, area: &tauri::PhysicalRect<i32, u32>) -> u64 {
        fn intersection(a: i32, w: u32, b: i32, v: u32) -> u64 {
            let end = (i64::from(a) + i64::from(w)).min(i64::from(b) + i64::from(v));
            (end - i64::from(a.max(b))).max(0) as u64
        }
        intersection(self.x, self.width, area.position.x, area.size.width)
            * intersection(self.y, self.height, area.position.y, area.size.height)
    }

    // Stored positions are outer physical coordinates, dimensions are inner physical pixels.
    // Older profiles have no DPI information, so keep their size subject to the logical minimum.
    fn fit(
        saved: Option<Self>,
        area: &tauri::PhysicalRect<i32, u32>,
        scale: f64,
        frame: tauri::PhysicalSize<u32>,
    ) -> Self {
        let source = saved
            .and_then(|g| g.scale)
            .filter(|s| s.is_finite() && *s > 0.)
            .unwrap_or(scale);
        let dimension = |size: Option<u32>, default: f64, min: f64, available: u32| {
            let logical = size.map_or(default, |n| f64::from(n) / source).max(min);
            ((logical * scale).round() as u32).min(available).max(1)
        };
        let position = |pos: Option<i32>, origin: i32, spare: u32| {
            pos.map_or_else(
                || origin.saturating_add_unsigned(spare / 2),
                |n| n.clamp(origin, origin.saturating_add_unsigned(spare)),
            )
        };
        let available_w = area.size.width.saturating_sub(frame.width).max(1);
        let available_h = area.size.height.saturating_sub(frame.height).max(1);
        let width = dimension(
            saved.map(|g| g.width),
            DEFAULT_WIDTH,
            MIN_WIDTH,
            available_w,
        );
        let height = dimension(
            saved.map(|g| g.height),
            DEFAULT_HEIGHT,
            MIN_HEIGHT,
            available_h,
        );
        Self {
            x: position(saved.map(|g| g.x), area.position.x, available_w - width),
            y: position(saved.map(|g| g.y), area.position.y, available_h - height),
            width,
            height,
            scale: Some(scale),
            maximized: saved.is_some_and(|g| g.maximized),
        }
    }
}

struct Desktop {
    profile: PathBuf,
    #[cfg(windows)]
    safe_graphics: bool,
    tray: AtomicBool,
    remember: AtomicBool,
    exiting: AtomicBool,
    placement: Mutex<Option<Geometry>>,
}

fn read<T: serde::de::DeserializeOwned>(file: &Path, max: u64) -> Option<T> {
    let meta = fs::symlink_metadata(file).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    let body = fs::read_to_string(file).ok()?;
    serde_json::from_str(body.trim_start_matches('\u{feff}')).ok()
}

pub fn profile_dir(app: &AppHandle) -> PathBuf {
    app.state::<Desktop>().profile.clone()
}

fn default_profile() -> Result<String> {
    #[cfg(windows)]
    let name = crate::backend::PACKAGE["distribution"]["userDataDirectory"]
        .as_str()
        .context("未配置应用目录")?;
    #[cfg(not(windows))]
    let name = "NeuralFrame";
    if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        bail!("无效的应用目录")
    }
    Ok(format!("{name}-Native"))
}
fn profile() -> Result<PathBuf> {
    let path = if let Some(dir) = std::env::var_os("NEURALFRAME_USER_DATA") {
        PathBuf::from(dir)
    } else {
        dirs::config_dir()
            .context("未找到配置目录")?
            .join(default_profile()?)
    };
    if !path.is_absolute() {
        bail!("必须指定绝对配置路径");
    }
    fs::create_dir_all(&path)?;
    if !path.symlink_metadata()?.is_dir() {
        bail!("无效的配置目录");
    }
    Ok(path)
}

fn event(window: &WebviewWindow, channel: &str, value: Value) {
    let _ = window.emit_to(
        "main",
        "neuralframe",
        json!({"channel":channel,"value":value}),
    );
}

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        event(&window, "window-visibility", json!(true));
    }
}

fn tray_menu(app: &AppHandle, labels: Labels) -> tauri::Result<Menu<tauri::Wry>> {
    let show = MenuItem::with_id(app, "show", labels.show, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", labels.quit, true, None::<&str>)?;
    Menu::with_items(app, &[&show, &PredefinedMenuItem::separator(app)?, &quit])
}

fn build_tray(app: &AppHandle) -> Result<()> {
    let icon = app.default_window_icon().context("缺少图标")?.clone();
    let menu = tray_menu(
        app,
        Labels {
            show: "打开 NeuralFrame".into(),
            quit: "退出".into(),
        },
    )?;
    TrayIconBuilder::with_id("desktop")
        .tooltip("NeuralFrame")
        .icon(icon)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, action| match action.id.as_ref() {
            "show" => show(app),
            "quit" => quit(app),
            _ => (),
        })
        .on_tray_icon_event(|icon, action| {
            if matches!(
                action,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show(icon.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

pub fn labels(app: &AppHandle, text: Labels) {
    if let Some(icon) = app.tray_by_id("desktop")
        && let Ok(menu) = tray_menu(app, text)
    {
        let _ = icon.set_menu(Some(menu));
    }
}
pub fn tray_enabled(app: &AppHandle, on: bool) {
    let enabled = app
        .tray_by_id("desktop")
        .is_some_and(|icon| icon.set_visible(on).is_ok() && on);
    app.state::<Desktop>()
        .tray
        .store(enabled, Ordering::Release);
    if !enabled
        && app
            .get_webview_window("main")
            .is_some_and(|w| !w.is_visible().unwrap_or(true))
    {
        show(app);
    }
}
pub fn remember(app: &AppHandle, on: bool) {
    let state = app.state::<Desktop>();
    state.remember.store(on, Ordering::Release);
    if !on {
        let _ = fs::remove_file(state.profile.join("window-native.json"));
    }
}

fn geometry(window: &WebviewWindow) -> Result<()> {
    let desktop = window.state::<Desktop>();
    let minimized = window.is_minimized()?;
    event(
        window,
        "window-visibility",
        json!(window.is_visible()? && !minimized),
    );
    if minimized {
        return Ok(());
    }
    let pos = window.outer_position()?;
    let size = window.inner_size()?;
    let max = window.is_maximized()?;
    let bounds = Geometry {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
        maximized: max,
        scale: window.scale_factor().ok(),
    };
    let changed = {
        let mut latest = desktop.placement.lock().unwrap();
        let changed = latest.is_none_or(|last| last.maximized != max);
        if let Some(old) = latest.as_mut().filter(|_| max) {
            old.maximized = true;
        } else if size.width > 0 && size.height > 0 {
            *latest = Some(bounds);
        }
        changed
    };
    if changed {
        event(window, "window-maximized", json!(max));
    }
    Ok(())
}

fn save(app: &AppHandle) {
    let state = app.state::<Desktop>();
    if !state.remember.load(Ordering::Acquire) {
        return;
    }
    let rect = *state.placement.lock().unwrap();
    if let Some(rect) = rect {
        let file = state.profile.join("window-native.json");
        if let Ok(json) = serde_json::to_vec(&rect)
            && let Err(e) = storage::atomic_write(&file, &json, true)
        {
            eprintln!("Window state: {e}");
        }
    }
}

pub fn quit(app: &AppHandle) {
    let requests = app.state::<Requests>().inner().clone();
    if !requests.close() {
        return;
    }
    save(app);
    #[cfg(windows)]
    {
        crate::components::stop_checks(app);
        if let Some(state) = app.try_state::<crate::backend::Backend>() {
            state.stop_updates();
        }
    }
    let app = app.clone();
    // Never block the UI thread while a worker needs its dialog or window.
    tauri::async_runtime::spawn_blocking(move || {
        requests.drain();
        finish(&app);
    });
}
pub fn finish(app: &AppHandle) {
    #[cfg(windows)]
    if let Some(overlay) = app.try_state::<crate::overlay::Overlay>() {
        overlay.shutdown();
    }
    app.state::<Desktop>()
        .exiting
        .store(true, Ordering::Release);
    app.exit(0);
}
pub fn is_exiting(app: &AppHandle) -> bool {
    app.try_state::<Desktop>()
        .is_none_or(|s| s.exiting.load(Ordering::Acquire))
}

fn restore(window: &WebviewWindow) -> Result<()> {
    let state = window.state::<Desktop>();
    let monitors = window.available_monitors()?;
    let Some(monitor) = window
        .primary_monitor()?
        .or_else(|| monitors.first().cloned())
    else {
        return Ok(());
    };
    let saved = *state.placement.lock().unwrap();
    let screen = saved
        .and_then(|g| {
            monitors
                .iter()
                .max_by_key(|m| g.overlap(m.work_area()))
                .filter(|m| g.overlap(m.work_area()) > 0)
        })
        .unwrap_or(&monitor);
    let scale = screen.scale_factor();
    let ratio = scale / window.scale_factor()?;
    let outer = window.outer_size()?;
    let inner = window.inner_size()?;
    let frame = tauri::PhysicalSize::new(
        (f64::from(outer.width.saturating_sub(inner.width)) * ratio).round() as u32,
        (f64::from(outer.height.saturating_sub(inner.height)) * ratio).round() as u32,
    );
    let bounds = Geometry::fit(saved, screen.work_area(), scale, frame);
    window.set_position(tauri::PhysicalPosition::new(bounds.x, bounds.y))?;
    window.set_size(tauri::PhysicalSize::new(bounds.width, bounds.height))?;
    if bounds.maximized {
        window.maximize()?;
    }
    Ok(())
}

#[cfg(windows)]
pub fn panel_options(app: &AppHandle) -> (PathBuf, bool) {
    let desktop = app.state::<Desktop>();
    (browser_data(app, &desktop.profile), desktop.safe_graphics)
}

fn browser_data(_app: &AppHandle, profile: &Path) -> PathBuf {
    // A newer Evergreen profile may not be readable by a pinned older engine.
    #[cfg(windows)]
    if _app.state::<crate::webview2::Runtime>().fixed {
        return profile.join("WebView2-Standalone");
    }
    profile.join("WebView2")
}

pub fn run(app: &AppHandle) -> Result<()> {
    let profile = profile()?;
    #[cfg(windows)]
    let backend = crate::backend::Backend::open(&profile, crate::service::resources()?)?;
    // Reuse the backend's parsed profile, retaining the desktop's size and
    // regular-file checks for window options. Never clone the scan cache.
    #[cfg(windows)]
    let (remember, safe_graphics, close_to_tray) = if profile
        .join("library.json")
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 32 * 1024 * 1024)
    {
        backend.read(|s| {
            (
                s["rememberWindow"] == true,
                s["safeGraphics"] == true,
                s["closeToTray"] != false,
            )
        })
    } else {
        (false, false, true)
    };
    #[cfg(not(windows))]
    let remember = read::<Value>(&profile.join("library.json"), 32 * 1024 * 1024)
        .is_some_and(|s| s["rememberWindow"] == true);
    let placement = if remember {
        read(&profile.join("window-native.json"), 2048)
    } else {
        None
    };
    app.manage(Desktop {
        profile: profile.clone(),
        #[cfg(windows)]
        safe_graphics,
        tray: AtomicBool::new(false),
        remember: AtomicBool::new(remember),
        exiting: AtomicBool::new(false),
        placement: Mutex::new(placement),
    });
    if let Err(e) = build_tray(app) {
        eprintln!("Tray: {e}");
    }
    #[cfg(windows)]
    {
        tray_enabled(app, close_to_tray);
        app.manage(crate::components::State::default());
        app.manage(backend);
        crate::overlay::Overlay::start(app, &profile);
    }
    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("NeuralFrame")
        .decorations(false)
        .resizable(true)
        .inner_size(DEFAULT_WIDTH, DEFAULT_HEIGHT)
        .min_inner_size(MIN_WIDTH, MIN_HEIGHT)
        .visible(false)
        .initialization_script(bridge_script(app.invoke_key()))
        .data_directory(browser_data(app, &profile))
        .on_navigation(|url| {
            crate::service::trusted(url)
                && matches!(url.path(), "/" | "/index.html" | "/overlay-preview.html")
        })
        .on_new_window(|_, _| NewWindowResponse::Deny);
    #[cfg(windows)]
    if safe_graphics {
        builder = builder.additional_browser_args("--disable-gpu");
    } else {
        // The existence of a WebView2 directory does not guarantee that the
        // previous process lived long enough to populate its shader cache.
        builder = builder.initialization_script(include_str!("first-paint.js"));
    }
    let window = builder.build()?;
    restore(&window)?;
    let win = window.clone();
    window.on_window_event(move |ev| {
        let app = win.app_handle();
        match ev {
            WindowEvent::CloseRequested { api, .. } if !is_exiting(app) => {
                api.prevent_close();
                if app.state::<Desktop>().tray.load(Ordering::Acquire) && win.hide().is_ok() {
                    save(app);
                    event(&win, "window-visibility", json!(false));
                } else {
                    quit(app);
                }
            }
            WindowEvent::Focused(state) => event(&win, "window-focus", json!(state)),
            WindowEvent::Resized(_)
            | WindowEvent::Moved(_)
            | WindowEvent::ScaleFactorChanged { .. } => {
                let _ = geometry(&win);
            }
            WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) => {
                event(&win, "native-hover", json!(false));
                if let Some(path) = paths.first() {
                    event(&win, "native-drop", json!(path));
                }
            }
            WindowEvent::DragDrop(DragDropEvent::Enter { .. }) => {
                event(&win, "native-hover", json!(true))
            }
            WindowEvent::DragDrop(DragDropEvent::Leave) => {
                event(&win, "native-hover", json!(false))
            }
            _ => (),
        }
    });
    window.show()?;
    geometry(&window)?;
    Ok(())
}

pub fn action(window: &WebviewWindow, action: &str) -> Result<Value> {
    match action {
        "minimize" => window.minimize()?,
        "maximize" => {
            if window.is_maximized()? {
                window.unmaximize()?
            } else {
                window.maximize()?
            }
        }
        "drag" => window.start_dragging()?,
        "close" => window.close()?,
        _ => bail!("未知的窗口操作"),
    }
    Ok(json!({"maximized":window.is_maximized().unwrap_or(false)}))
}

pub fn report_setup(error: &anyhow::Error) {
    platform::error("无法启动 NeuralFrame", &format!("{error:#}"));
}

#[cfg(test)]
mod tests {
    use super::Geometry;
    use tauri::{PhysicalPosition, PhysicalRect, PhysicalSize};

    fn area(x: i32, y: i32, width: u32, height: u32) -> PhysicalRect<i32, u32> {
        PhysicalRect {
            position: PhysicalPosition::new(x, y),
            size: PhysicalSize::new(width, height),
        }
    }

    #[test]
    fn legacy_placement_respects_logical_minimum_and_frame() {
        let old = serde_json::from_str(
            r#"{"x":2470,"y":1480,"width":960,"height":640,"maximized":false}"#,
        )
        .unwrap();
        let rect = Geometry::fit(
            Some(old),
            &area(0, 0, 2560, 1528),
            1.5,
            PhysicalSize::new(22, 11),
        );
        assert_eq!((rect.width, rect.height), (1440, 960));
        assert_eq!((rect.x, rect.y), (1098, 557));
        assert_eq!(rect.scale, Some(1.5));
    }

    #[test]
    fn dpi_changes_preserve_normal_size_on_a_left_hand_display() {
        let old = Geometry {
            x: -1900,
            y: -200,
            width: 2400,
            height: 1500,
            scale: Some(2.),
            maximized: true,
        };
        let left = area(-1920, -240, 1920, 1200);
        assert!(old.overlap(&left) > old.overlap(&area(0, 0, 2560, 1528)));
        let rect = Geometry::fit(Some(old), &left, 1.5, PhysicalSize::new(22, 11));
        assert_eq!((rect.width, rect.height), (1800, 1125));
        assert_eq!((rect.x, rect.y), (old.x, old.y));
        assert!(rect.maximized);
    }

    #[test]
    fn work_area_wins_on_small_displays_even_for_out_of_range_profiles() {
        let small = area(30, 40, 1280, 700);
        let old = Geometry {
            x: i32::MAX,
            y: i32::MIN,
            width: u32::MAX,
            height: 1,
            scale: Some(0.),
            ..Default::default()
        };
        assert_eq!(old.overlap(&small), 0);
        for saved in [None, Some(old)] {
            let rect = Geometry::fit(saved, &small, 1.5, PhysicalSize::new(22, 11));
            assert_eq!((rect.x, rect.y), (30, 40));
            assert_eq!((rect.width, rect.height), (1258, 689));
        }
    }
}
