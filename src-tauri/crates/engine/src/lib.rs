//! Shared file and library primitives. No WebView or JS dependency.
#[cfg(windows)]
pub mod archive;
pub mod artwork;
#[cfg(windows)]
pub mod components;
#[cfg(windows)]
pub mod credentials;
pub mod directory;
#[cfg(windows)]
pub mod discovery;
#[cfg(windows)]
pub mod download;
#[cfg(windows)]
pub mod hardware;
#[cfg(windows)]
pub mod history;
#[cfg(windows)]
pub mod library;
#[cfg(windows)]
pub mod maintenance;
pub mod panel;
pub mod pe;
#[cfg(windows)]
pub mod preset;
pub mod profile;
#[cfg(windows)]
pub mod review;
#[cfg(windows)]
pub mod runtime;
pub mod scan;
#[cfg(windows)]
pub mod software;
pub mod storage;
#[cfg(windows)]
pub mod windows_path;
