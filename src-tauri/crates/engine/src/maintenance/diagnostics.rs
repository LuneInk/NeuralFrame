//! The main window owns at most four independent, single-use previews.
//! Save dialogs do not hold a lock. Revalidate the ticket at publication.
mod facts;
mod logs;
use super::*;
use crate::{components::path_key, storage};
use anyhow::{Result, ensure};
pub use facts::{environment_facts, summary};
pub use logs::{Source, TAIL_BYTES, report, sources};
use regex::Regex;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{LazyLock, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub const TTL: Duration = Duration::from_secs(600);

#[derive(Debug)]
pub struct Report {
    pub text: String,
    pub count: usize,
}
impl Report {
    pub fn save(&self, file: &Path) -> Result<()> {
        storage::atomic_write(file, self.text.as_bytes(), true)?;
        Ok(())
    }
}
struct Entry {
    token: String,
    dir: String,
    mode: String,
    report: Report,
    expires: Instant,
    busy: bool,
}
#[derive(Default)]
pub struct Previews(Mutex<VecDeque<Entry>>);
pub struct Lease<'a> {
    owner: &'a Previews,
    token: String,
}
impl Previews {
    fn pending(&self) -> MutexGuard<'_, VecDeque<Entry>> {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        guard.retain(|e| e.expires > now);
        guard
    }
    pub fn clear(&self) {
        self.pending().clear()
    }
    pub fn discard(&self, token: &str) -> bool {
        let mut pending = self.pending();
        let old = pending.len();
        pending.retain(|r| r.token != token);
        pending.len() < old
    }
    pub fn remember(&self, dir: &Path, mode: &str, report: Report) -> Value {
        let token = Uuid::new_v4().to_string();
        let mut queue = self.pending();
        if queue.len() >= 4 {
            queue.pop_front();
        }
        let reply = json!({"ok":true,"previewText":report.text,"shareToken":token});
        queue.push_back(Entry {
            token,
            dir: path_key(dir),
            mode: mode.to_string(),
            report,
            expires: Instant::now() + TTL,
            busy: false,
        });
        reply
    }
    pub fn claim(&self, dir: &Path, mode: &str, token: &str) -> Option<Lease<'_>> {
        let mut queue = self.pending();
        let entry = queue
            .iter_mut()
            .find(|r| r.token == token && !r.busy && r.mode == mode && r.dir == path_key(dir))?;
        entry.busy = true;
        Some(Lease {
            owner: self,
            token: token.to_owned(),
        })
    }
}
impl Lease<'_> {
    pub fn publish(self, file: &Path) -> Result<Option<usize>> {
        let mut queue = self.owner.pending();
        let Some(index) = queue.iter().position(|r| r.token == self.token && r.busy) else {
            return Ok(None);
        };
        queue[index].report.save(file)?;
        Ok(queue.remove(index).map(|r| r.report.count))
    }
}
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(entry) = self
            .owner
            .pending()
            .iter_mut()
            .find(|r| r.token == self.token)
        {
            entry.busy = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn summary_never_echoes_opaque_machine_or_user_supplied_values() -> Result<()> {
        let secret = r"C:\Users\Private\PCI\VEN_1000\secret.exe";
        let data = json!({
            "version":"1.2.3-beta.7","platform":"win32","snapshot":{"adapters":[
                {"name":format!("NVIDIA GeForce RTX 4080 SUPER {secret}"),"kind":"discrete","driver":"3.4.5"},
                {"name":secret,"kind":secret,"driver":secret}
            ]},
            "manifest":{"route":"native","game":{"api":"dxgi","apiLabel":secret}},
            "failure":{"code":"errNoWriteAccess","api":secret,"outcome":"rolledBack",
                "issues":[{"kind":"missing","phase":"beforeCommit","rel":secret},{"kind":secret,"phase":secret}]}
        });
        let text = summary(&data, "2025-01-01T00:00:00.000Z")?;
        assert!(
            text.contains("RTX 4080 SUPER (discrete, driver 3.4.5)")
                && text.contains("beforeCommit / missing: 1")
        );
        assert!(!text.contains("Private") && !text.contains("secret"));
        assert!(text.contains("api: dxgi") && text.contains("app: 1.2.3-beta.7"));
        Ok(())
    }
    #[test]
    fn approved_log_paths_are_rechecked_and_large_tails_bounded() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let game = tmp.path();
        let file = game.join("ReShade.log");
        fs::write(&file, vec![b'x'; TAIL_BYTES as usize + 9])?;
        let approved = sources(game, None, Path::new(""));
        fs::write(game.join("OptiScaler.log"), "late source")?;
        let (text, found) = report(
            game,
            None,
            Path::new(""),
            &json!({"activity":"first\nsecond"}),
            "now",
            Some(&approved),
        )?;
        assert_eq!(found.len(), 1);
        assert!(text.contains("[the first 9 bytes are omitted") && !text.contains("late source"));
        assert!(text.contains("first\nsecond"));
        fs::remove_file(file)?;
        let (_, found) = report(
            game,
            None,
            Path::new(""),
            &Value::Null,
            "now",
            Some(&approved),
        )?;
        assert!(found.is_empty());
        Ok(())
    }
    #[test]
    fn expiry_concurrency_eviction_and_save_retry_do_not_cross_previews() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let game = tmp.path();
        let file = game.join("out.txt");
        let queue = Previews::default();
        let create = |body: &str| {
            queue.remember(
                game,
                "share",
                Report {
                    text: body.into(),
                    count: 0,
                },
            )["shareToken"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let old = create("old");
        for _ in 0..4 {
            create("different");
        }
        assert!(queue.claim(game, "share", &old).is_none());
        let token = create("approved text");
        assert!(queue.claim(game, "full", &token).is_none());
        assert!(queue.claim(&game.join("other"), "share", &token).is_none());
        let lease = queue.claim(game, "share", &token).unwrap();
        assert!(queue.claim(game, "share", &token).is_none());
        drop(lease);
        assert!(
            queue
                .claim(game, "share", &token)
                .unwrap()
                .publish(game)
                .is_err()
        );
        assert_eq!(
            queue.claim(game, "share", &token).unwrap().publish(&file)?,
            Some(0)
        );
        assert_eq!(fs::read_to_string(&file)?, "approved text");
        assert!(queue.claim(game, "share", &token).is_none());
        let token = create("expired");
        let lease = queue.claim(game, "share", &token).unwrap();
        queue.pending().back_mut().unwrap().expires = Instant::now();
        assert_eq!(lease.publish(&file)?, None);
        let token = create("discarded");
        let lease = queue.claim(game, "share", &token).unwrap();
        assert!(queue.discard(&token));
        assert_eq!(lease.publish(&file)?, None);
        assert_eq!(fs::read_to_string(file)?, "approved text");
        Ok(())
    }
}
