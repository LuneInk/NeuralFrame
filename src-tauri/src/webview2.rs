//! WebView2 has to be available before creating Tauri's event loop. All
//! recovery UI here uses Win32, never the renderer it is trying to start.
use crate::{platform, service};
use anyhow::{Context, Result, ensure};
use neuralframe_engine::{hardware, storage::checked_child};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
};
use windows_sys::Win32::{
    Globalization::GetUserDefaultUILanguage, System::SystemInformation::GetSystemDirectoryW,
};

const DOWNLOAD: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";
const RELEASES: &str = "https://github.com/LuneInk/NeuralFrame/releases/latest";
const INSTALLER: &str = "MicrosoftEdgeWebview2Setup.exe";
const BROWSER_DIR: &str = "WEBVIEW2_BROWSER_EXECUTABLE_FOLDER";
static PINS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../build/webview2.json")).expect("WebView2 inputs")
});

pub struct Runtime {
    pub fixed: bool,
    pub version: String,
}

fn tr<'a>(zh: &'a str, en: &'a str) -> &'a str {
    // SAFETY: no parameters. No profile or renderer is needed at this stage.
    if unsafe { GetUserDefaultUILanguage() } & 0x3ff == 4 {
        zh
    } else {
        en
    }
}

// Keep the verified file locked against changes while launching it. In
// particular never execute a same-named file from PATH, the game or a URL.
fn verified(path: &Path, size: &Value, expected: &Value) -> Result<File> {
    let mut file = OpenOptions::new().read(true).share_mode(1).open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && Some(meta.len()) == size.as_u64(),
        "WebView2 size mismatch"
    );
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    ensure!(
        format!("{:x}", hash.finalize()) == expected.as_str().unwrap_or_default(),
        "WebView2 SHA-256 mismatch"
    );
    Ok(file)
}

fn bootstrapper(root: &Path) -> Result<(PathBuf, File)> {
    let file = checked_child(root, INSTALLER)?;
    let pin = &PINS["bootstrapper"];
    let guard = verified(&file, &pin["size"], &pin["sha256"])?;
    Ok((file, guard))
}

fn install(root: &Path) -> Result<()> {
    let (file, _guard) = bootstrapper(root)?;
    // The signed installer owns progress, cancellation and any Windows prompts.
    let status = Command::new(file)
        .current_dir(root)
        .arg("/install")
        .status()?;
    ensure!(status.success(), "WebView2 installer {status}");
    Ok(())
}

fn detected() -> Option<String> {
    tauri::webview_version()
        .ok()
        .filter(|v| !v.trim().is_empty() && v != "0.0.0.0")
}

fn choose(title: &str, detail: &str, actions: &[&str]) -> Option<usize> {
    let cancel = actions.len();
    let mut buttons = actions.to_vec();
    buttons.push(tr("退出", "Exit"));
    let options = json!({"title":"NeuralFrame","message":title,"detail":detail,
        "buttons":buttons,"defaultId":cancel,"cancelId":cancel});
    match platform::confirm(None, &options) {
        Ok(i) => (i < cancel).then_some(i),
        Err(_) => {
            platform::error("NeuralFrame", &format!("{title}\n\n{detail}"));
            None
        }
    }
}

fn open_page(url: &str) {
    if open::that_detached(url).is_err() {
        platform::error(
            "NeuralFrame",
            &format!(
                "{}\n{url}",
                tr(
                    "无法打开浏览器，请手动访问",
                    "Open this address in your browser"
                )
            ),
        );
    }
}

fn evergreen(root: &Path) -> Option<Runtime> {
    let mut last = String::new();
    loop {
        if let Some(version) = detected() {
            return Some(Runtime {
                fixed: false,
                version,
            });
        }
        let can_install = bootstrapper(root).is_ok() && std::env::var_os(BROWSER_DIR).is_none();
        let detail = if can_install {
            tr(
                "主界面和 F8 面板需要 Microsoft Edge WebView2。你可以联网安装，或到微软官网下载。离线电脑请使用 Standalone 独立版。",
                "The main window and F8 panel need Microsoft Edge WebView2. Install it online or download it from Microsoft. For offline use, choose the Standalone ZIP.",
            )
        } else {
            tr(
                "内置安装程序不可用或浏览器路径已被指定。请检查 WebView2 路径，或从微软官网安装或修复运行库，再重新检测。离线电脑请使用 Standalone 独立版。",
                "The installer is unavailable or the browser path was overridden. Check the path, or install or repair WebView2 from Microsoft and check again. For offline use, choose the Standalone ZIP.",
            )
        };
        let mut actions = vec![
            tr("微软官网", "Microsoft website"),
            tr("重新检测", "Check again"),
        ];
        if can_install {
            actions.push(tr("联网安装", "Install online"));
        }
        let prompt = format!("{last}{detail}\n\n{DOWNLOAD}");
        match choose(
            tr(
                "未检测到可用的 WebView2 运行库",
                "WebView2 Runtime is unavailable",
            ),
            &prompt,
            &actions,
        )? {
            0 => open_page(DOWNLOAD),
            1 => last.clear(),
            2 if can_install => {
                last = match install(root) {
                    Ok(()) => tr(
                        "安装后仍未检测到运行库。\n",
                        "The runtime is still unavailable after installation.\n",
                    )
                    .to_owned(),
                    Err(e) => format!(
                        "{} ({e})\n",
                        tr("安装未完成", "Installation did not finish")
                    ),
                }
            }
            _ => return None,
        }
    }
}

// Fixed Version 120+ requires read/execute access for both application package
// groups on Windows 10. Grant it only inside this verified local browser folder.
// https://learn.microsoft.com/microsoft-edge/webview2/concepts/distribution
fn windows10_permissions(root: &Path, browser: &Path) -> Result<()> {
    if !matches!(hardware::windows_build(), Some(10240..22000)) {
        return Ok(());
    }
    let marker = checked_child(root, ".webview2-acl-v1")?;
    if marker.is_file() {
        return Ok(());
    }
    let mut path = [0u16; 260];
    // SAFETY: the buffer has the stated capacity, and we check the returned length.
    let len = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    ensure!(
        len > 0 && len < path.len(),
        "Windows system directory unavailable"
    );
    let system = PathBuf::from(String::from_utf16(&path[..len])?);
    let status = Command::new(system.join("icacls.exe"))
        .arg(browser)
        .args([
            "/grant",
            "*S-1-15-2-2:(OI)(CI)(RX)",
            "*S-1-15-2-1:(OI)(CI)(RX)",
        ])
        .creation_flags(0x08000000)
        .output()?
        .status;
    ensure!(status.success(), "WebView2 folder permissions ({status})");
    let _ = File::create_new(marker);
    Ok(())
}

fn fixed_folder(root: &Path) -> Result<PathBuf> {
    let folder = checked_child(root, "WebView2")?;
    ensure!(
        !matches!(folder.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::UNC(..)|std::path::Prefix::VerbatimUNC(..))),
        "UNC path"
    );
    for name in [
        "msedge.dll",
        "icudtl.dat",
        "resources.pak",
        "EBWebView/x64/EmbeddedBrowserWebView.dll",
    ] {
        ensure!(
            checked_child(&folder, name)?.is_file(),
            "Missing WebView2/{name}"
        );
    }
    let pin = &PINS["fixed"];
    verified(
        &checked_child(&folder, "msedgewebview2.exe")?,
        &pin["exeSize"],
        &pin["exeSha256"],
    )?;
    windows10_permissions(root, &folder)?;
    Ok(folder)
}

fn fixed(root: &Path) -> Result<Runtime> {
    let folder = fixed_folder(root)?;
    // SAFETY: Windows only, before Tauri creates any worker threads. This
    // process-local override applies to the main window and the F8 webview.
    unsafe { std::env::set_var(BROWSER_DIR, &folder) };
    let version = detected().context("WebView2 Fixed Version unavailable")?;
    ensure!(
        PINS["fixed"]["version"] == version,
        "Unexpected WebView2 version {version}"
    );
    Ok(Runtime {
        fixed: true,
        version,
    })
}

fn standalone(root: &Path) -> Result<bool> {
    if cfg!(debug_assertions) && !root.join("build.json").exists() {
        return Ok(false);
    }
    let manifest = checked_child(root, "build.json")?;
    ensure!(
        manifest.metadata()?.len() <= 4096,
        "Invalid runtime/build.json"
    );
    let info: Value = serde_json::from_slice(&fs::read(manifest)?)?;
    match info["webview2"].as_str() {
        Some("fixed") if info["browserVersion"] == PINS["fixed"]["version"] => Ok(true),
        Some("evergreen") => Ok(false),
        _ => anyhow::bail!("Invalid WebView2 edition"),
    }
}

pub fn prepare() -> Option<Runtime> {
    loop {
        let result = service::resources().and_then(|root| {
            if standalone(&root)? {
                fixed(&root).map(Some)
            } else {
                Ok(evergreen(&root))
            }
        });
        let error = match result {
            Ok(runtime) => return runtime,
            Err(e) => e,
        };
        let help = tr(
            "请将完整压缩包解压到新的本地目录，保留 runtime 文件夹。Windows 10 需要能设置内置浏览器目录的读取权限。",
            "Extract the complete ZIP into a new local folder, keeping the runtime directory. Windows 10 needs permission to set read access on the browser folder.",
        );
        match choose(
            tr(
                "无法加载随包运行组件",
                "Bundled runtime could not be loaded",
            ),
            &format!("{help}\n\n{error:#}\n{RELEASES}"),
            &[
                tr("重新检测", "Check again"),
                tr("下载完整包", "Download package"),
            ],
        )? {
            0 => continue,
            _ => {
                open_page(RELEASES);
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mismatched_files_never_run() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(INSTALLER);
        assert!(bootstrapper(dir.path()).is_err());
        fs::write(&file, b"hello").unwrap();
        assert!(bootstrapper(dir.path()).is_err());
        let hash = json!(format!("{:x}", Sha256::digest(b"hello")));
        assert!(verified(&file, &json!(5), &hash).is_ok());
        fs::write(&file, b"other").unwrap();
        assert!(verified(&file, &json!(5), &hash).is_err());
    }
    #[test]
    fn incomplete_standalone_never_falls_through_to_system_browser() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let manifest = dir.join("build.json");
        fs::write(&manifest, br#"{"webview2":"evergreen"}"#).unwrap();
        assert!(!standalone(dir).unwrap());
        fs::write(&manifest, br#"{"webview2":"fixed","browserVersion":"0.0"}"#).unwrap();
        assert!(standalone(dir).is_err());
        fs::write(
            &manifest,
            json!({"webview2":"fixed","browserVersion":PINS["fixed"]["version"]}).to_string(),
        )
        .unwrap();
        assert!(standalone(dir).unwrap());
        assert!(fixed_folder(dir).is_err());
    }
}
