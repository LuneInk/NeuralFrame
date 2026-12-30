//! Share import and protocol checks so an unservable poster never replaces the previous cover.
#[cfg(windows)]
mod cache;
#[cfg(windows)]
mod service;
#[cfg(windows)]
pub mod steam;
#[cfg(all(windows, test))]
mod tests;
#[cfg(windows)]
pub use cache::*;
#[cfg(windows)]
pub use service::{Profile, Service, set_poster};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};
pub const LIMIT: u64 = 32 * 1024 * 1024;
pub fn mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else if bytes.get(4..12) == Some(b"ftypavif") {
        Some("image/avif")
    } else {
        None
    }
}

pub fn read(path: &Path) -> io::Result<(&'static str, Vec<u8>)> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected an image of at most 32 MiB",
        )
    };
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(invalid());
    }
    let f = File::open(path)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    f.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(invalid());
    }
    Ok((mime(&bytes).ok_or_else(invalid)?, bytes))
}
pub fn import(source: &Path, dest: &Path) -> io::Result<()> {
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_lowercase();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unsupported poster extension",
        ));
    }
    let (_, bytes) = read(source)?;
    crate::storage::atomic_write(dest, &bytes, true)
}
