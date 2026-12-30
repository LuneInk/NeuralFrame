//! Native file services for the existing rule engine.
#[cfg(windows)]
pub mod archive;
#[cfg(windows)]
pub mod components;
#[cfg(windows)]
pub mod download;
#[cfg(windows)]
pub mod hardware;
#[cfg(windows)]
pub mod library;
pub mod profile;
#[cfg(windows)]
pub mod runtime;
#[path = "storage.rs"]
pub mod storage_api;

use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Buffer},
};
use napi_derive::napi;
use neuralframe_engine::{pe::Pe, scan, storage};
use std::{io, path::Path};

#[cfg(windows)]
#[napi(object)]
pub struct GameRegistration {
    pub name: String,
    pub title: String,
    pub location: String,
    pub publisher: String,
    pub url: String,
    pub icon: String,
    pub uninstall: String,
}

#[cfg(windows)]
#[napi]
pub fn game_registrations(store: String) -> Result<Vec<GameRegistration>> {
    let records = neuralframe_engine::discovery::registrations(&store).map_err(failure)?;
    Ok(records
        .into_iter()
        .map(|r| GameRegistration {
            name: r.name,
            title: r.title,
            location: r.location,
            publisher: r.publisher,
            url: r.url,
            icon: r.icon,
            uninstall: r.uninstall,
        })
        .collect())
}

#[cfg(windows)]
#[napi]
pub fn steam_value(name: String) -> Option<String> {
    neuralframe_engine::discovery::steam_value(&name)
}

#[cfg(windows)]
#[napi]
pub fn xbox_roots() -> Vec<String> {
    neuralframe_engine::discovery::xbox_roots()
}

#[cfg(windows)]
#[napi]
pub fn drive_roots() -> Vec<String> {
    neuralframe_engine::discovery::drives()
}

#[napi]
pub fn overlay_frame(png: Buffer, sequence: u32) -> Result<Buffer> {
    neuralframe_engine::panel::packet(&png, sequence)
        .map(Buffer::from)
        .map_err(failure)
}

#[cfg(windows)]
#[napi]
pub fn protect(input: Buffer) -> Result<Buffer> {
    neuralframe_engine::credentials::protect(&input)
        .map(Buffer::from)
        .map_err(failure)
}

#[cfg(windows)]
#[napi]
pub fn unprotect(input: Buffer) -> Result<Buffer> {
    neuralframe_engine::credentials::unprotect(&input)
        .map(Buffer::from)
        .map_err(failure)
}

fn failure(e: io::Error) -> Error {
    let code = match e.kind() {
        _ if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) => "EBUSY",
        io::ErrorKind::NotFound => "ENOENT",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::AlreadyExists => "EEXIST",
        io::ErrorKind::InvalidInput => "EINVAL",
        io::ErrorKind::NotADirectory => "ENOTDIR",
        io::ErrorKind::IsADirectory => "EISDIR",
        _ => "EIO",
    };
    Error::from_reason(format!("{code}: {e}"))
}

fn publication_failure(e: io::Error) -> Error {
    // libuv reports a denied Windows rename as EPERM. Preserve that contract
    // for journal callers without changing read-side permission errors.
    if cfg!(windows) && e.raw_os_error() == Some(5) {
        Error::from_reason(format!("EPERM: {e}"))
    } else {
        failure(e)
    }
}

#[napi]
pub fn bitness(file: String, dll: bool, exe: bool) -> Result<Option<u32>> {
    Ok(Pe::open(Path::new(&file))
        .map_err(failure)?
        .and_then(|p| p.bitness(dll, exe)))
}

#[napi]
pub fn has_exports(file: String, names: Vec<String>, module: Option<String>) -> Result<bool> {
    Ok(Pe::open(Path::new(&file))
        .map_err(failure)?
        .is_some_and(|mut p| p.has_exports(&names, module.as_deref())))
}

#[napi]
pub fn interface_digest(file: String) -> Result<Option<String>> {
    Ok(Pe::open(Path::new(&file))
        .map_err(failure)?
        .and_then(|mut p| p.interface_digest()))
}

#[napi]
pub fn imports(file: String) -> Result<Vec<String>> {
    match Pe::open(Path::new(&file)).map_err(failure)? {
        Some(mut pe) => pe.imports().map_err(failure),
        None => Ok(vec![]),
    }
}

#[napi]
pub fn version_blob(file: String) -> Result<Option<Buffer>> {
    match Pe::open(Path::new(&file)).map_err(failure)? {
        Some(mut pe) => Ok(pe.version_blob().map_err(failure)?.map(Buffer::from)),
        None => Ok(None),
    }
}

#[napi]
pub fn find_markers(file: String, patterns: Vec<String>) -> Result<Vec<String>> {
    scan::find_markers(Path::new(&file), &patterns).map_err(failure)
}

#[napi]
pub fn checked_child(root: String, relative: String) -> Result<String> {
    storage::checked_child(Path::new(&root), &relative)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(failure)
}

#[napi]
pub fn write_atomic(file: String, text: String, flush: bool) -> Result<()> {
    storage::atomic_write(Path::new(&file), text.as_bytes(), flush).map_err(publication_failure)
}

pub struct FileHash(String);

#[napi(object)]
pub struct DirectoryItems {
    pub folders: Vec<String>,
    pub files: Vec<String>,
}

pub struct DirectoryScan(String);
impl Task for DirectoryScan {
    type Output = neuralframe_engine::directory::Listing;
    type JsValue = DirectoryItems;
    fn compute(&mut self) -> Result<Self::Output> {
        neuralframe_engine::directory::game_entries(Path::new(&self.0)).map_err(failure)
    }
    fn resolve(&mut self, _env: Env, listing: Self::Output) -> Result<Self::JsValue> {
        Ok(DirectoryItems {
            folders: listing.folders,
            files: listing.files,
        })
    }
}

#[napi]
pub fn game_entries(dir: String) -> AsyncTask<DirectoryScan> {
    AsyncTask::new(DirectoryScan(dir))
}

impl Task for FileHash {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        storage::sha256(Path::new(&self.0)).map_err(|err| {
            if err.kind() == io::ErrorKind::InvalidData {
                return Error::from_reason("ESTALE: file changed while hashing");
            }
            failure(err)
        })
    }
    fn resolve(&mut self, _env: Env, value: String) -> Result<String> {
        Ok(value)
    }
}

#[napi]
pub fn file_sha256(file: String) -> AsyncTask<FileHash> {
    AsyncTask::new(FileHash(file))
}

pub struct Publication {
    file: String,
    text: String,
}
impl Task for Publication {
    type Output = ();
    type JsValue = ();
    fn compute(&mut self) -> Result<()> {
        storage::atomic_write(Path::new(&self.file), self.text.as_bytes(), true)
            .map_err(publication_failure)
    }
    fn resolve(&mut self, _env: Env, _: ()) -> Result<()> {
        Ok(())
    }
}

#[napi]
pub fn publish_json(file: String, text: String) -> AsyncTask<Publication> {
    AsyncTask::new(Publication { file, text })
}
