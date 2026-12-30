use napi::{Env, Error, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use neuralframe_engine::archive;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[napi]
pub struct ArchiveJob {
    cancel: Arc<AtomicBool>,
}
impl Default for ArchiveJob {
    fn default() -> Self {
        Self::new()
    }
}
#[napi]
impl ArchiveJob {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            cancel: Arc::new(false.into()),
        }
    }
    #[napi]
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    #[napi]
    pub fn unpack(&self, file: String, dir: String) -> AsyncTask<Extract> {
        AsyncTask::new(Extract {
            file,
            dir,
            cancel: self.cancel.clone(),
        })
    }
}
pub struct Extract {
    file: String,
    dir: String,
    cancel: Arc<AtomicBool>,
}
impl Task for Extract {
    type Output = ();
    type JsValue = ();
    fn compute(&mut self) -> Result<()> {
        archive::unpack(Path::new(&self.file), Path::new(&self.dir), &self.cancel)
            .map_err(|e| Error::from_reason(e.to_string()))
    }
    fn resolve(&mut self, _env: Env, _: ()) -> Result<()> {
        Ok(())
    }
}
pub struct Mapping(String, String, Vec<String>, Vec<String>);
impl Task for Mapping {
    type Output = String;
    type JsValue = String;
    fn compute(&mut self) -> Result<String> {
        archive::map_files(
            Path::new(&self.0),
            &self.1,
            std::mem::take(&mut self.2),
            std::mem::take(&mut self.3),
        )
        .map(|v| v.to_string())
        .map_err(|e| Error::from_reason(e.to_string()))
    }
    fn resolve(&mut self, _env: Env, out: String) -> Result<String> {
        Ok(out)
    }
}
#[napi]
pub fn map_files(
    dir: String,
    component: String,
    required: Vec<String>,
    optional: Vec<String>,
) -> AsyncTask<Mapping> {
    AsyncTask::new(Mapping(dir, component, required, optional))
}
