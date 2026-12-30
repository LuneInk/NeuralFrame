//! One browsing scan at a time, with the latest visible game ahead of
//! background cards and explicit refreshes. Deployment uses its own reads.
use super::{Inspection, Result, anyhow};
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, LazyLock, Mutex, OnceLock},
};

type Slot = Arc<OnceLock<Option<Arc<Inspection>>>>;
struct Job {
    key: Option<String>,
    slot: Slot,
    selected: bool,
    explicit: bool,
}

#[derive(Default)]
struct Queue {
    active: Option<Job>,
    pending: VecDeque<Job>,
}

impl Queue {
    fn register(&mut self, key: Option<String>, selected: bool) -> Slot {
        if selected {
            self.pending.retain_mut(|job| {
                if job.selected && job.key != key {
                    job.selected = false;
                    if !job.explicit {
                        let _ = job.slot.set(None);
                        return false;
                    }
                }
                true
            });
        }
        if key.is_some() {
            if let Some(job) = self.active.as_ref().filter(|job| job.key == key) {
                return job.slot.clone();
            }
            if let Some(job) = self.pending.iter_mut().find(|job| job.key == key) {
                job.selected |= selected;
                job.explicit |= !selected;
                return job.slot.clone();
            }
        }
        let slot = Arc::new(OnceLock::new());
        self.pending.push_back(Job {
            key,
            slot: slot.clone(),
            selected,
            explicit: !selected,
        });
        slot
    }

    fn start(&mut self, slot: &Slot) -> bool {
        if self.active.is_some() {
            return false;
        }
        let i = self
            .pending
            .iter()
            .position(|job| job.selected)
            .unwrap_or(0);
        if self
            .pending
            .get(i)
            .is_none_or(|job| !Arc::ptr_eq(&job.slot, slot))
        {
            return false;
        }
        self.active = self.pending.remove(i);
        true
    }
}

#[derive(Default)]
struct Scheduler {
    queue: Mutex<Queue>,
    ready: Condvar,
}

struct Permit<'a>(&'a Scheduler);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut queue = self.0.queue.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(job) = queue.active.take() {
            // A failed worker must also release callers sharing its slot.
            let _ = job.slot.set(None);
        }
        self.0.ready.notify_all();
    }
}

impl Scheduler {
    fn enter(&self, key: Option<String>, selected: bool) -> (Slot, Option<Permit<'_>>) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let slot = queue.register(key, selected);
        if selected {
            // A superseded selection need not wait for the current disk read.
            self.ready.notify_all();
        }
        loop {
            if slot.get().is_some() {
                return (slot, None);
            }
            if queue.start(&slot) {
                return (slot, Some(Permit(self)));
            }
            queue = self.ready.wait(queue).unwrap_or_else(|e| e.into_inner());
        }
    }
}

static READS: LazyLock<Scheduler> = LazyLock::new(Scheduler::default);

pub(super) fn inspect(
    key: String,
    selected: bool,
    read: impl FnOnce() -> Inspection,
) -> Result<Arc<Inspection>> {
    let (slot, permit) = READS.enter(Some(key), selected);
    if let Some(_active) = permit {
        let result = Arc::new(read());
        let _ = slot.set(Some(result.clone()));
        return Ok(result);
    }
    slot.get()
        .cloned()
        .flatten()
        .ok_or_else(|| anyhow!("SELECTION_SUPERSEDED"))
}

pub(super) fn background<T>(read: impl FnOnce() -> T) -> T {
    let (_, _active) = READS.enter(None, false);
    read()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_selection_wakes_the_stale_caller_before_the_active_scan_finishes() {
        use std::{sync::mpsc, thread, time::Duration};
        let scheduler = Scheduler::default();
        let (events, received) = mpsc::channel();
        let request = |key: &'static str| {
            let (slot, permit) = scheduler.enter(Some(key.to_owned()), true);
            events
                .send((key, permit.is_some(), matches!(slot.get(), Some(None))))
                .unwrap();
        };
        let limit = Duration::from_secs(5);
        thread::scope(|scope| {
            let (_, first) = scheduler.enter(Some("A".into()), true);
            scope.spawn(|| request("B"));
            let (pending, _) = scheduler
                .ready
                .wait_timeout_while(scheduler.queue.lock().unwrap(), limit, |queue| {
                    queue.pending.is_empty()
                })
                .unwrap();
            assert_eq!(pending.pending.front().unwrap().key.as_deref(), Some("B"));
            drop(pending);
            scope.spawn(|| request("C"));
            assert_eq!(received.recv_timeout(limit).unwrap(), ("B", false, true));
            drop(first);
            assert_eq!(received.recv_timeout(limit).unwrap(), ("C", true, false));
        });
    }

    #[test]
    fn selected_game_precedes_shared_explicit_reads_and_background_cards() {
        let mut queue = Queue::default();
        let a = queue.register(Some("A".into()), true);
        assert!(queue.start(&a));
        let b = queue.register(Some("B".into()), true);
        let shared = queue.register(Some("B".into()), false);
        assert!(Arc::ptr_eq(&shared, &b));
        let card = queue.register(None, false);
        let c = queue.register(Some("C".into()), true);
        assert!(Arc::ptr_eq(&c, &queue.register(Some("C".into()), true)));
        assert!(b.get().is_none());
        assert!(!queue.start(&c));
        queue.active = None;
        assert!(!queue.start(&b));
        assert!(!queue.start(&card));
        assert!(queue.start(&c));
        queue.active = None;
        assert!(queue.start(&b));
        queue.active = None;
        assert!(queue.start(&card));
    }

    #[test]
    fn superseded_selection_is_settled_while_running_and_explicit_callers_survive() {
        let mut queue = Queue::default();
        let a = queue.register(Some("A".into()), true);
        assert!(queue.start(&a));
        let stale = queue.register(Some("B".into()), true);
        let shared = queue.register(Some("B".into()), true);
        let c = queue.register(Some("C".into()), true);
        assert!(matches!(stale.get(), Some(None)));
        assert!(matches!(shared.get(), Some(None)));
        assert!(a.get().is_none());
        let retry = queue.register(Some("B".into()), false);
        assert!(!Arc::ptr_eq(&retry, &stale));
        assert!(Arc::ptr_eq(&a, &queue.register(Some("A".into()), true)));
        assert!(matches!(c.get(), Some(None)));
        queue.active = None;
        assert!(queue.start(&retry));
    }
}
