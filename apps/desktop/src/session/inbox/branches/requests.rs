//! Visible checkout watches. Each lookup owns its reply channel, so dropping a watch
//! also discards late results after navigation or a branch change.
use super::forge::{Identity, Page, Request, Search};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, mpsc};

pub(crate) static WATCHES: opencode_kernel::Slot<std::cell::RefCell<Watches>> = opencode_kernel::Slot::new();

#[derive(PartialEq, Eq)]
pub(crate) struct SubscriptionInputs {
    pub tabs: (u32, u64),
    pub sessions: (u32, u64),
    pub source: (u32, u64),
    pub server: opencode_kit::servers::ServerKey,
    pub sidecar: u64,
    pub panel: bool,
}

#[derive(Default)]
pub(crate) struct Watches {
    inputs: Option<SubscriptionInputs>,
    panel_dirs: HashSet<String>,
    revision: u64,
    visible: HashSet<String>,
    wanted: BTreeMap<String, u64>,
    generation: u64,
    // Sidecar resolves aliases and session subdirectories to the same checkout.
    roots: HashMap<String, String>,
    snapshots: HashMap<String, (String, Option<Identity>)>,
    entries: HashMap<String, Watch>,
    // Outlive hidden or invalidated watches until their worker actually exits.
    workers: HashMap<String, Arc<()>>,
}

#[derive(Default)]
enum Watch {
    #[default]
    Due,
    NextPage(Search),
    Loading(mpsc::Receiver<Event>),
    Settled(Option<Request>),
}

enum Event {
    Start(mpsc::Receiver<Event>),
    Finished(Option<Request>),
    NextPage(Search),
}

impl Watch {
    fn step(&mut self, event: Event) -> bool {
        match (&self, event) {
            (Self::Due | Self::NextPage(_), Event::Start(replies)) => *self = Self::Loading(replies),
            (Self::Loading(_), Event::NextPage(search)) => *self = Self::NextPage(search),
            (Self::Loading(_), Event::Finished(request)) => {
                let changed = request.is_some();
                *self = Self::Settled(request);
                return changed;
            }
            _ => {}
        }
        false
    }
}

impl Watches {
    pub(crate) fn begin_view(&mut self) {
        self.visible.clear();
    }

    pub(crate) fn badge(&mut self, dir: &str, wake: Option<&rune::Waker>) -> Option<&Request> {
        if !std::path::Path::new(dir).is_absolute() {
            return None;
        }
        if self.visible.insert(dir.into()) && !self.wanted.contains_key(dir) && let Some(wake) = wake { wake(); }
        self.request(dir)
    }

    pub(crate) fn request(&self, dir: &str) -> Option<&Request> {
        match self.entries.get(self.roots.get(dir)?)? {
            Watch::Settled(request) => request.as_ref(),
            _ => None,
        }
    }

    pub(crate) fn label(&self, dir: &str) -> Option<&str> {
        Some(self.snapshots.get(self.roots.get(dir)?)?.0.as_str())
    }

    pub(crate) fn subscribe(
        &mut self,
        inputs: SubscriptionInputs,
        tab_dirs: impl FnOnce() -> HashSet<String>,
    ) -> (u64, &BTreeMap<String, u64>) {
        if !inputs.panel { self.visible.clear(); }
        if self.inputs.as_ref() == Some(&inputs) && self.panel_dirs == self.visible {
            return (self.revision, &self.wanted);
        }
        self.inputs = Some(inputs);
        self.panel_dirs.clone_from(&self.visible);
        let mut dirs = tab_dirs();
        dirs.extend(self.visible.iter().cloned());
        let before = (self.generation, self.wanted.len());
        self.wanted.retain(|d, _| dirs.contains(d));
        self.roots.retain(|d, _| dirs.contains(d));
        self.prune();
        for dir in dirs {
            self.wanted.entry(dir).or_insert_with(|| {
                self.generation += 1;
                self.generation
            });
        }
        if before != (self.generation, self.wanted.len()) {
            self.revision = self.revision.wrapping_add(1);
        }
        (self.revision, &self.wanted)
    }

    fn prune(&mut self) {
        let roots: HashSet<_> = self.roots.values().collect();
        self.snapshots.retain(|r, _| roots.contains(r));
        self.entries.retain(|r, _| roots.contains(r));
    }

    pub(crate) fn disconnected(&mut self) {
        self.roots.clear();
        self.prune();
    }

    pub(crate) fn received(&mut self, message: &Value) -> bool {
        let (Some(dir), Some(generation)) = (message["directory"].as_str(), message["generation"].as_u64()) else { return false };
        if self.wanted.get(dir) != Some(&generation) { return false; }
        let snapshot = &message["checkout"];
        let Some(root) = snapshot["root"].as_str() else {
            let removed = self.roots.remove(dir).is_some();
            self.prune();
            return removed;
        };
        let display = &snapshot["display"];
        let text = match display["kind"].as_str() {
            Some("branch" | "bookmark") => display["name"].as_str(),
            Some("change") => display["id"].as_str().map(|id| &id[..id.len().min(12)]),
            Some("detached") => display["commit"].as_str().map(|id| &id[..id.len().min(12)]),
            _ => None,
        };
        let Some(label) = text else { return false };
        let identity = Identity::from_snapshot(&snapshot["review"]);
        let value = (label.to_owned(), identity);
        let moved = self.roots.insert(dir.into(), root.into()).as_deref() != Some(root);
        let changed = self.snapshots.get(root) != Some(&value);
        if changed {
            self.entries.remove(root);
            self.snapshots.insert(root.into(), value);
        }
        if moved { self.prune(); }
        changed || moved
    }

    pub(crate) fn poll(&mut self, wake: Option<&rune::Waker>) -> bool {
        self.workers.retain(|_, token| Arc::strong_count(token) > 1);
        let mut changed = false;
        for (key, (_, id)) in &self.snapshots {
            let Some(id) = id else { continue };
            let watch = self.entries.entry(key.clone()).or_default();
            if let Watch::Loading(replies) = watch {
                let event = match replies.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => continue,
                    Err(mpsc::TryRecvError::Disconnected) => Event::Finished(None),
                };
                changed |= watch.step(event);
            }
            if self.workers.len() >= 4 || self.workers.contains_key(key) { continue; }
            if !matches!(watch, Watch::Due | Watch::NextPage(_)) { continue; }
            let mut search = match std::mem::take(watch) {
                Watch::NextPage(search) => search,
                _ => Search::default(),
            };
            let (send, replies) = mpsc::channel();
            watch.step(Event::Start(replies));
            let id = id.clone();
            let wake = wake.cloned();
            let token = Arc::new(());
            let worker = Arc::clone(&token);
            if rune::task::spawn("project-request", move || {
                let reply = match search.page(&id) {
                    Ok(Page::Done(request)) => Event::Finished(request),
                    Ok(Page::More) => Event::NextPage(search),
                    Err(()) => Event::Finished(None),
                };
                drop(send.send(reply));
                drop(worker);
                if let Some(w) = wake { w(); }
            }).is_ok() {
                self.workers.insert(key.clone(), token);
            } else {
                watch.step(Event::Finished(None));
            }
        }
        changed
    }
}
