//! Test-only transport. A missed expectation is an offline 404, never a
//! fallback to the network. Neither the fixture nor its request log sees tokens.
use super::*;
use components::updates::{self, http::*};
use std::sync::Mutex;
struct Mock<'a> {
    replies: &'a Value,
    log: Mutex<Vec<Value>>,
}
impl Http for Mock<'_> {
    fn send(&self, req: Request, token: Option<&str>, tx: &Transfer) -> anyhow::Result<Reply> {
        let item = &self.replies[&req.url];
        self.log.lock().unwrap().push(json!({"url":req.url,"auth":token.is_some(),"etag":req.etag,"head":req.kind==Kind::Head}));
        if item["cancel"] == true {
            tx.cancel(false);
            tx.check()?
        }
        let code = item["status"]
            .as_u64()
            .unwrap_or(if item.is_null() { 404 } else { 200 }) as u16;
        let body = if let Some(s) = item["text"].as_str() {
            s.as_bytes().to_vec()
        } else if let Some(body) = item.get("json") {
            serde_json::to_vec(body)?
        } else {
            Vec::new()
        };
        anyhow::ensure!(body.len() <= req.limit, TOO_LARGE);
        let headers = item["headers"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.to_lowercase(), v.as_str().unwrap().to_owned()))
            .collect();
        Ok(Reply {
            url: item["finalUrl"].as_str().unwrap_or(&req.url).to_owned(),
            code,
            headers,
            body,
        })
    }
}
pub(super) fn check(lib: &Library, input: &Value) -> anyhow::Result<Value> {
    let mock = Mock {
        replies: &input["replies"],
        log: Mutex::default(),
    };
    let result = updates::check(
        lib,
        input["repository"].as_str(),
        input["manual"] == true,
        &mock,
        &Transfer::default(),
    )?;
    Ok(json!({"result":result,"calls":mock.log.into_inner().unwrap()}))
}

pub(super) fn download(lib: &Library, input: &Value) -> anyhow::Result<Value> {
    let progress = Mutex::new(Vec::new());
    let tx = Transfer::default();
    let result = updates::fetch::download_with(
        lib,
        input["id"].as_str().unwrap_or_default(),
        &tx,
        &json!("file://offline"),
        |v| progress.lock().unwrap().push(v),
        |c, dest, event| {
            if input["cancel"] == true {
                tx.cancel(input["discard"] == true);
                tx.check()?;
            }
            event(json!({"stage":"download","loaded":0,"total":c["size"]}));
            std::fs::copy(input["file"].as_str().unwrap_or_default(), dest)?;
            Ok(())
        },
    )?;
    Ok(json!({"result":result,"progress":progress.into_inner().unwrap()}))
}
