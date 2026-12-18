//! One-shot checkout reads for this window's restore. Workers never own filesystem watches.
use crate::session::agents::{checkout_snapshot_once, startup_candidates::{StartupCandidates, relevant_dirs}};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;

use super::{Identity, Request, Source, Watches, Watch, WORKERS};

#[derive(Default)]
pub(super) struct Startup {
    pub candidates: StartupCandidates,
    pub dirs: HashMap<String, Read>,
    pub waiting_for_live: HashSet<String>,
    /// Retain the receiver even after a directory is canceled so the concurrency bound holds.
    workers: HashMap<String, mpsc::Receiver<Option<serde_json::Value>>>,
    /// Share a finished lookup with aliases that have yet to resolve in this batch.
    pub settled: HashMap<String, (Identity, Option<Request>)>,
}

pub(super) enum Read {
    Queued,
    Reading,
    AwaitingForge,
}

impl Startup {
    pub fn running(&self) -> usize {
        self.workers.len()
    }

    pub fn completed(&mut self) -> Vec<(String, serde_json::Value)> {
        let mut results = Vec::new();
        self.workers.retain(|dir, receive| {
            let result = match receive.try_recv() {
                Ok(value) => value,
                Err(mpsc::TryRecvError::Disconnected) => None,
                Err(mpsc::TryRecvError::Empty) => return true,
            };
            if matches!(self.dirs.get(dir), Some(Read::Reading)) {
                if let Some(value) = result {
                    results.push((dir.clone(), value));
                } else {
                    self.dirs.remove(dir);
                }
            }
            false
        });
        results
    }

    pub fn launch<'a>(&mut self, slots: usize, relevant: impl Fn() -> &'a HashSet<String>, wake: Option<&rune::Waker>) {
        if slots == 0 || !self.dirs.values().any(|r| matches!(r, Read::Queued)) { return; }
        let relevant = relevant();
        self.dirs.retain(|dir, read| !matches!(read, Read::Queued) || relevant.contains(dir));
        let queued = self.dirs.iter_mut().filter(|(dir, read)| matches!(read, Read::Queued) && !self.workers.contains_key(*dir))
            .take(slots).map(|(dir, _)| dir.clone()).collect::<Vec<_>>();
        for dir in queued {
            let (send, receive) = mpsc::channel();
            let directory = dir.to_owned();
            let worker_wake = wake.cloned();
            if rune::task::spawn("startup-checkout", move || {
                let snapshot = checkout_snapshot_once(&directory);
                let _ = send.send(snapshot);
                if let Some(w) = worker_wake { w(); }
            }).is_err() {
                // A failed spawn closes the sender; consume it via the usual completion path.
                if let Some(w) = wake { w(); }
            }
            self.workers.insert(dir.clone(), receive);
            self.dirs.insert(dir, Read::Reading);
        }
    }
}

impl Watches {
    pub(crate) fn poll(&mut self, s: &crate::App) -> bool {
        let wake = s.waker.as_ref();
        for dir in self.startup.candidates.poll(s) {
            if self.wanted.contains_key(&dir) {
                if !self.roots.contains_key(&dir) { self.startup.waiting_for_live.insert(dir); }
            } else if !self.idle.displays.contains_key(&dir) {
                self.startup.dirs.entry(dir).or_insert(Read::Queued);
            }
        }
        if self.wanted.is_empty() && self.startup.dirs.is_empty() && self.startup.running() == 0 && self.workers.is_empty() {
            if self.startup.candidates.finished() { self.startup.settled.clear(); }
            return false;
        }
        let relevant = std::cell::OnceCell::new();
        let relevant = || relevant.get_or_init(|| relevant_dirs(s));
        let mut changed = false;
        for (dir, snapshot) in self.startup.completed() {
            if relevant().contains(&dir) {
                changed |= self.observe(&dir, &snapshot, Source::Startup);
            }
            if self.roots.contains_key(&dir) {
                self.startup.dirs.insert(dir, Read::AwaitingForge);
            } else {
                self.startup.dirs.remove(&dir);
            }
        }
        self.workers.retain(|_, token| std::sync::Arc::strong_count(token) > 1);
        // Prefer reporting all local labels before slow forge requests occupy the workers.
        let slots = WORKERS.saturating_sub(self.workers.len() + self.startup.running());
        self.startup.launch(slots, relevant, wake);
        changed |= self.poll_requests(wake);
        let mut done = Vec::new();
        for (dir, read) in &self.startup.dirs {
            if !matches!(read, Read::AwaitingForge) { continue; }
            let root = &self.roots[dir];
            if let Some(id) = &self.snapshots[root].1 {
                match self.entries.get(root) {
                    Some(Watch::Settled(request)) => {
                        if relevant().contains(dir) {
                            self.startup.settled.insert(root.clone(), (id.clone(), request.clone()));
                        }
                    }
                    Some(Watch::Stale(_)) => {}
                    _ => continue,
                }
            }
            if relevant().contains(dir) && let Some(display) = self.display(dir) {
                self.idle.insert(dir, display);
            }
            done.push(dir.clone());
        }
        if !done.is_empty() {
            for dir in done {
                self.startup.dirs.remove(&dir);
                self.roots.remove(&dir);
            }
            self.prune();
            changed = true;
        }
        if self.startup.candidates.finished() && self.startup.dirs.is_empty() && self.startup.waiting_for_live.is_empty() {
            self.startup.settled.clear();
        }
        changed
    }
}
