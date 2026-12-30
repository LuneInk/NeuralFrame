//! Per-user DPAPI storage for optional GitHub metadata access. A revision
//! gates the quota cache. Clearing settings also invalidates in-flight verification.
use super::{http::*, *};
use crate::{credentials, download::Transfer};
use base64::prelude::*;
use uuid::Uuid;

#[derive(Default)]
pub struct Access(Mutex<u64>);

#[derive(Default)]
pub struct Credentials {
    pub(super) token: Option<String>,
    pub(super) revision: Value,
    pub(super) locked: bool,
}
fn valid_token(s: &str) -> bool {
    s.strip_prefix("ghp_")
        .or_else(|| s.strip_prefix("github_pat_"))
        .is_some_and(|t| {
            (20..=240).contains(&t.len())
                && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}
fn read(profile: &Path) -> Result<Credentials> {
    let file = safe(profile, "component-github.json")?;
    if !file.try_exists()? {
        return Ok(Credentials::default());
    }
    ensure!(file.metadata()?.len() <= 16384, "locked");
    let record = read_json(&file, Value::Null)?;
    ensure!(
        record["revision"].is_string() && current_access(profile, &record["revision"]),
        "locked"
    );
    let encrypted = BASE64_STANDARD.decode(text(&record["encrypted"]))?;
    let token = String::from_utf8(credentials::unprotect(&encrypted)?)?;
    ensure!(valid_token(&token), "locked");
    Ok(Credentials {
        token: Some(token),
        revision: record["revision"].clone(),
        locked: false,
    })
}
pub fn load(profile: &Path) -> Credentials {
    read(profile).unwrap_or_else(|_| Credentials {
        locked: true,
        ..Default::default()
    })
}
impl Access {
    pub fn clear(&self, profile: &Path) -> Result<()> {
        let mut guard = self.0.lock().unwrap();
        *guard = guard.wrapping_add(1);
        let path = safe(profile, "component-github.json")?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn configure(&self, profile: &Path, value: &Value, http: &impl Http) -> Result<Value> {
        if value.is_null() {
            self.clear(profile)?;
            return Ok(json!({"ok":true,"access":access_status(profile)}));
        }
        let token = text(value).trim();
        if !valid_token(token) {
            return Ok(json!({"ok":false,"code":"invalid"}));
        }
        let version = {
            let mut guard = self.0.lock().unwrap();
            *guard = guard.wrapping_add(1);
            *guard
        };
        let verify = || json!({"ok":false,"code":"verify"});
        let Ok(reply) = http.send(
            Request::new(Kind::Verify, "https://api.github.com/rate_limit", 0),
            Some(token),
            &Transfer::default(),
        ) else {
            return Ok(verify());
        };
        if reply.code == 401 {
            return Ok(json!({"ok":false,"code":"invalid"}));
        }
        let Some(quota) = reply
            .quota()
            .filter(|q| reply.ok() && q["limit"].as_i64().unwrap_or_default() > 60)
        else {
            return Ok(verify());
        };
        let guard = self.0.lock().unwrap();
        if *guard != version {
            return Ok(json!({"ok":false,"code":"locked"}));
        }
        let Ok(encrypted) = credentials::protect(token.as_bytes()) else {
            return Ok(json!({"ok":false,"code":"locked"}));
        };
        let data = json!({"revision":Uuid::new_v4().to_string(),"encrypted":BASE64_STANDARD.encode(encrypted)});
        write_json(&safe(profile, "component-github.json")?, &data)?;
        Ok(json!({"ok":true,"access":access_status(profile),"quota":quota}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Verify<'a> {
        code: u16,
        limit: usize,
        clear: Option<(&'a Access, &'a Path)>,
    }
    impl Http for Verify<'_> {
        fn send(&self, req: Request, token: Option<&str>, _: &Transfer) -> Result<Reply> {
            assert!(req.kind == Kind::Verify && token.is_some());
            if let Some((access, path)) = self.clear {
                access.clear(path)?;
            }
            Ok(Reply {
                code: self.code,
                headers: std::collections::HashMap::from([
                    ("x-ratelimit-limit".to_owned(), self.limit.to_string()),
                    ("x-ratelimit-remaining".into(), "3".into()),
                    ("x-ratelimit-reset".into(), "99".into()),
                ]),
                body: vec![],
                url: req.url,
            })
        }
    }
    #[test]
    fn reset_during_verification_cannot_recreate_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let access = Access::default();
        let token = format!("ghp_{}", "A".repeat(26));
        let mut service = Verify {
            code: 200,
            limit: 60,
            clear: None,
        };
        assert_eq!(
            access
                .configure(dir, &json!("not a token"), &service)
                .unwrap()["code"],
            "invalid"
        );
        assert_eq!(
            access.configure(dir, &json!(token), &service).unwrap()["code"],
            "verify"
        );
        service.limit = 5000;
        assert_eq!(
            access.configure(dir, &json!(token), &service).unwrap()["ok"],
            true
        );
        assert_eq!(load(dir).token.unwrap(), token);
        let file = dir.join("component-github.json");
        assert!(!fs::read_to_string(&file).unwrap().contains(&token));
        fs::write(&file, "{}").unwrap();
        assert!(load(dir).locked);
        service.clear = Some((&access, dir));
        assert_eq!(
            access.configure(dir, &json!(token), &service).unwrap()["code"],
            "locked"
        );
        assert!(!file.exists());
    }
}
