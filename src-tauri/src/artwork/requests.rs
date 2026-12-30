use super::{Artwork, matches};
use crate::{
    backend::{Backend, Context},
    platform,
};
use anyhow::{Result, anyhow};
use neuralframe_engine::artwork::{self, Profile};
use serde_json::{Value, json};
use std::path::Path;
use tauri::Manager;

pub const CHANNELS: &[&str] = &["art-status", "art-fetch", "set-poster"];

impl Profile for Backend {
    fn root(&self) -> &Path {
        &self.profile
    }
    fn with_identity<R>(&self, key: &str, source: &str, read: impl FnOnce(u64) -> R) -> Option<R> {
        let view = self.view.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(game) = view.games.iter().find(|g| g["key"] == key)
            && artwork::identity(game["name"].as_str().unwrap_or_default(), &game["appid"])
                != source
        {
            return None;
        }
        Some(read(view.generation))
    }
    fn record(&self, key: &str) -> Value {
        self.read(|state| state["art"][key].clone())
    }
    fn update<T>(&self, apply: impl FnOnce(&mut Value) -> T) -> Result<T> {
        self.mutate(|state| Ok(apply(state)))
    }
    fn matches(&self, source: &str, reported: &str) -> bool {
        source == reported || matches(source, reported)
    }
}

pub fn handle(ctx: &Context<'_>) -> Result<Value> {
    if ctx.channel == "art-status" {
        return Ok(json!({"available":true}));
    }
    let dir = ctx
        .arg(0)
        .as_str()
        .map(Path::new)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| anyhow!("无效的游戏目录"))?;
    if ctx.channel == "set-poster" {
        let picked = platform::request(
            ctx.app,
            "pick",
            json!({
                "title":ctx.text("选择游戏封面","Choose a game cover"),"properties":["openFile"],
                "filters":[{"name":ctx.text("图片","Images"),"extensions":["jpg","jpeg","png","webp"]}]
            }),
        )?;
        let Some(source) = picked["filePaths"][0]
            .as_str()
            .filter(|_| picked["canceled"] != true)
        else {
            return Ok(Value::Null);
        };
        let error = ctx.text("无法保存封面设置", "Could not save the cover setting");
        return artwork::set_poster(ctx.backend, dir, Path::new(source), &error);
    }
    let state = ctx.app.state::<Artwork>();
    Ok(tauri::async_runtime::block_on(state.service.fetch(
        ctx.backend,
        dir,
        ctx.arg(1).as_str().unwrap_or_default(),
        ctx.arg(2),
        ctx.arg(3).as_str().unwrap_or_default(),
        ctx.arg(4),
    )))
}
