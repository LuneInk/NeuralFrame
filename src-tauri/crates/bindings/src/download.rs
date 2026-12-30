use napi::{Env, Error, Result, Task, bindgen_prelude::AsyncTask};
use napi_derive::napi;
use neuralframe_engine::download::{Asset, Progress};
use std::sync::Arc;
use tokio::sync::watch;

#[napi]
pub struct DownloadJob {
    progress: Arc<Progress>,
    cancel: watch::Sender<bool>,
}
impl Default for DownloadJob {
    fn default() -> Self {
        Self::new()
    }
}
#[napi]
impl DownloadJob {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            progress: Arc::default(),
            cancel: watch::channel(false).0,
        }
    }
    #[napi]
    pub fn progress(&self) -> Vec<u32> {
        let (bytes, connections) = self.progress.snapshot();
        vec![bytes as u32, connections]
    }
    #[napi]
    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }
    #[napi]
    pub fn receive(
        &self,
        url: String,
        size: u32,
        sha256: String,
        cache_root: String,
        destination: String,
    ) -> AsyncTask<Receive> {
        AsyncTask::new(Receive {
            asset: Some(Asset {
                url,
                size: size.into(),
                sha256,
                cache_root: cache_root.into(),
                destination: destination.into(),
            }),
            progress: self.progress.clone(),
            cancel: self.cancel.subscribe(),
        })
    }
}
pub struct Receive {
    asset: Option<Asset>,
    progress: Arc<Progress>,
    cancel: watch::Receiver<bool>,
}
impl Task for Receive {
    type Output = Option<String>;
    type JsValue = Option<String>;
    fn compute(&mut self) -> Result<Self::Output> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(super::failure)?;
        let asset = self
            .asset
            .take()
            .ok_or_else(|| Error::from_reason("Download already started"))?;
        let result = runtime.block_on(asset.receive(self.progress.clone(), self.cancel.clone()));
        Ok(result.err().map(|e| serde_json::to_string(&e).unwrap()))
    }
    fn resolve(&mut self, _env: Env, out: Self::Output) -> Result<Self::JsValue> {
        Ok(out)
    }
}
