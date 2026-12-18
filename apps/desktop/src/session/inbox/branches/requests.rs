//! Checkout watches for viewed, working, and cooling sessions. Each lookup owns its reply channel, so dropping a watch
//! also discards late results after navigation or a branch change.
mod startup;
use startup::Startup;
use super::forge::{Identity, Page, Request, Search};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, mpsc};

const WORKERS: usize = 4;

pub(crate) static WATCHES: opencode_kernel::Slot<std::cell::RefCell<Watches>> = opencode_kernel::Slot::new();

/// A restored tab outside the first page receives a separate GET for its session info.
pub(crate) fn missing_tab_info(s: &crate::App, error: &opencode_kit::wire_error::WireError) {
    if error.method != "GET" || error.status() != Some(404) { return; }
    let Some(segment) = error.path.strip_prefix("/api/session/").filter(|p| !p.contains(['/', '?'])) else { return };
    let Some((id, _)) = url::form_urlencoded::parse(segment.as_bytes()).next() else { return };
    let server = crate::servers::runtime::active(s);
    if let Some(tab) = s.tabs.iter().find(|tab| tab.is(server, &id) && !tab.is_draft()) {
        s.kernel.slots.get(&WATCHES).borrow_mut().startup.candidates.missing_info(tab.key());
    }
}

/// Keep presentation data only while a local tab or Projects session can use it.
pub(crate) fn retained_dirs(s: &crate::App) -> HashSet<String> {
    use crate::session::agents::checkout_tabs::local_tab;
    let active = crate::servers::runtime::active(s);
    let mut dirs: HashSet<_> = s.tabs.iter()
        .filter_map(|tab| crate::session::agents::startup_candidates::tab_directory(s, tab))
        .map(|dir| dir.into_owned()).collect();
    if local_tab(s, active) {
        dirs.extend(s.sessions.iter().filter(|i| i.archived().is_none()).map(|i| i.directory.clone()));
    }
    dirs
}

#[derive(PartialEq, Eq)]
pub(crate) struct SubscriptionInputs {
    pub tabs: (u64, u64),
    pub sessions: (u64, u64),
    pub source: (u64, u64),
    pub server: opencode_kit::servers::ServerKey,
    pub sidecar: u64,
    pub activity: u64,
    pub inbox: (u64, u64),
}

#[derive(Default)]
pub(crate) struct Watches {
    startup: Startup,
    inputs: Option<SubscriptionInputs>,
    revision: u64,
    // Last published values for directories without a fresh live subscription.
    idle: Idle,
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
struct Idle {
    displays: HashMap<String, Display>,
    bytes: usize,
}

impl Idle {
    fn insert(&mut self, dir: &str, display: Display) {
        let bytes = display.bytes(dir);
        if self.displays.len() < 512 && self.bytes + bytes <= 2 * 1024 * 1024
            && let std::collections::hash_map::Entry::Vacant(slot) = self.displays.entry(dir.to_owned())
        {
            slot.insert(display);
            self.bytes += bytes;
        }
    }

    fn remove(&mut self, dir: &str) -> Option<Display> {
        let display = self.displays.remove(dir)?;
        self.bytes -= display.bytes(dir);
        Some(display)
    }

    fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.displays.retain(|dir, display| {
            if keep(dir) { return true; }
            self.bytes -= display.bytes(dir);
            false
        });
        if self.displays.capacity() > 4 * self.displays.len().max(16) {
            self.displays.shrink_to(2 * self.displays.len());
        }
    }
}

// Keep only presentation data. A resumed lookup owns a new channel and search cursor.
struct Display {
    label: String,
    request: Option<Box<(Identity, Request)>>,
}

impl Display {
    fn bytes(&self, dir: &str) -> usize {
        let mut bytes = size_of::<(String, Self)>() + dir.len() + self.label.capacity();
        if let Some((id, request)) = self.request.as_deref() {
            bytes += size_of::<(Identity, Request)>() + id.heap_bytes()
                + request.title.capacity() + request.url.capacity();
            if let Some(t) = &request.target {
                bytes += size_of_val(t.as_ref()) + t.source.capacity() + t.repository.capacity()
                    + t.head.capacity() + t.base.capacity();
            }
        }
        bytes
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Startup,
    RestoredLive,
    Live,
}

#[derive(Default)]
enum Watch {
    #[default]
    Due,
    NextPage(Search, Option<Box<Request>>),
    Loading(mpsc::Receiver<Event>, Option<Box<Request>>),
    Stale(Box<Request>),
    Settled(Option<Request>),
}

enum Event {
    Resume(Box<Request>),
    Recheck,
    Start(mpsc::Receiver<Event>),
    Failed,
    Finished(Option<Request>),
    NextPage(Search),
}

impl Watch {
    fn request(&self) -> Option<&Request> {
        match self {
            Self::Settled(request) => request.as_ref(),
            Self::Loading(_, previous) | Self::NextPage(_, previous) => previous.as_deref(),
            Self::Stale(request) => Some(request),
            Self::Due => None,
        }
    }

    fn step(&mut self, event: Event) -> bool {
        match (&mut *self, event) {
            (Self::Due, Event::Resume(request)) => *self = Self::NextPage(Search::default(), Some(request)),
            (Self::Loading(_, previous) | Self::NextPage(_, previous), Event::Resume(request)) if previous.is_none() => {
                *previous = Some(request);
            }
            (Self::Stale(_), Event::Recheck) => {
                if let Self::Stale(request) = std::mem::take(self) {
                    *self = Self::NextPage(Search::default(), Some(request));
                }
            }
            (Self::Settled(request), Event::Recheck) => {
                *self = Self::NextPage(Search::default(), request.take().map(Box::new));
            }
            (Self::Due, Event::Start(replies)) => *self = Self::Loading(replies, None),
            (Self::NextPage(_, previous), Event::Start(replies)) => *self = Self::Loading(replies, previous.take()),
            (Self::Loading(_, previous), Event::NextPage(search)) => *self = Self::NextPage(search, previous.take()),
            (Self::Loading(_, previous), Event::Failed) => {
                // A failed read cannot confirm a target for publishing or prove it disappeared.
                *self = previous.take().map_or(Self::Settled(None), Self::Stale);
            }
            (Self::Loading(_, previous), Event::Finished(request)) => {
                let changed = request.as_ref() != previous.as_deref();
                // Preserve the published target identity across an unchanged recheck.
                let request = if changed { request } else { previous.take().map(|r| *r) };
                *self = Self::Settled(request);
                return changed;
            }
            _ => {}
        }
        false
    }
}

impl Watches {
    pub(crate) fn request(&self, dir: &str) -> Option<&Request> {
        if let Some(display) = self.idle.displays.get(dir) { return display.request.as_deref().map(|(_, r)| r); }
        self.entries.get(self.roots.get(dir)?)?.request()
    }

    pub(crate) fn request_pending(&self, dir: &str) -> bool {
        self.idle.displays.contains_key(dir) || self.roots.get(dir).is_some_and(|root| {
            self.snapshots.get(root).is_some_and(|(_, id)| id.is_some())
                && !matches!(self.entries.get(root), Some(Watch::Settled(_)))
        })
    }

    pub(crate) fn recheck(&mut self, dir: &str) {
        if let Some(root) = self.roots.get(dir)
            && let Some(watch) = self.entries.get_mut(root)
        {
            watch.step(Event::Recheck);
            self.startup.settled.remove(root);
        }
    }

    pub(crate) fn label(&self, dir: &str) -> Option<&str> {
        if let Some(display) = self.idle.displays.get(dir) { return Some(&display.label); }
        Some(self.snapshots.get(self.roots.get(dir)?)?.0.as_str())
    }

    #[cfg(feature = "perf-monitor")]
    pub(crate) fn idle_bytes(&self) -> usize {
        self.idle.bytes
    }

    fn display(&self, dir: &str) -> Option<Display> {
        if self.idle.displays.contains_key(dir) { return None; }
        let root = self.roots.get(dir)?;
        let (label, id) = self.snapshots.get(root)?;
        let request = id.as_ref().zip(self.entries.get(root).and_then(Watch::request))
            .map(|(id, request)| Box::new((id.clone(), request.clone())));
        Some(Display { label: label.clone(), request })
    }

    pub(crate) fn subscribe(
        &mut self,
        inputs: SubscriptionInputs,
        live_dirs: impl FnOnce() -> HashSet<String>,
        retained_dirs: impl FnOnce() -> HashSet<String>,
    ) -> (u64, &BTreeMap<String, u64>) {
        if self.inputs.as_ref() == Some(&inputs) { return (self.revision, &self.wanted); }
        self.inputs = Some(inputs);
        let dirs = live_dirs();
        for dir in self.wanted.keys().filter(|dir| !dirs.contains(*dir)) {
            if let Some(display) = self.display(dir) {
                self.idle.insert(dir, display);
            }
        }
        if !self.idle.displays.is_empty() {
            let retained = retained_dirs();
            self.idle.retain(|dir| dirs.contains(dir) || retained.contains(dir));
        }
        let before = (self.generation, self.wanted.len());
        self.wanted.retain(|d, _| dirs.contains(d));
        self.startup.waiting_for_live.retain(|dir| dirs.contains(dir));
        for dir in &dirs {
            if self.startup.dirs.remove(dir).is_some() && let Some(display) = self.display(dir) {
                // Keep the published value until the live snapshot confirms the current identity.
                self.idle.insert(dir, display);
            }
        }
        self.roots.retain(|d, _| dirs.contains(d) || self.startup.dirs.contains_key(d));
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
        for dir in self.wanted.keys() {
            if let Some(display) = self.display(dir) {
                self.idle.insert(dir, display);
            }
        }
        self.roots.retain(|dir, _| self.startup.dirs.contains_key(dir));
        self.prune();
    }

    pub(crate) fn received(&mut self, message: &Value) -> bool {
        let (Some(dir), Some(generation)) = (message["directory"].as_str(), message["generation"].as_u64()) else { return false };
        if self.wanted.get(dir) != Some(&generation) { return false; }
        let idle = self.idle.remove(dir);
        let first = self.startup.waiting_for_live.remove(dir);
        let changed = self.observe(dir, &message["checkout"], if first { Source::RestoredLive } else { Source::Live });
        let Some(display) = idle else { return changed };
        // Projects and Review share this value while the forge revalidates it. Never
        // seed a different repository, branch or revision from a matching label alone.
        if let Some(cached) = display.request
            && let Some(root) = self.roots.get(dir)
            && let Some((label, Some(id))) = self.snapshots.get(root)
            && label == &display.label && id == &cached.0
        {
            self.entries.entry(root.clone()).or_default().step(Event::Resume(Box::new(cached.1)));
        }
        true
    }

    fn observe(&mut self, dir: &str, snapshot: &Value, source: Source) -> bool {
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
        // An asynchronous one-shot read can arrive after a newer live observation of the same root.
        let changed = self.snapshots.get(root) != Some(&value) && (source != Source::Startup
            || !self.roots.iter().any(|(dir, observed)| observed == root && self.wanted.contains_key(dir)));
        if changed {
            self.entries.remove(root);
            if source == Source::Live {
                self.startup.settled.remove(root);
            } else if let Some((id, request)) = self.startup.settled.get(root)
                && value.1.as_ref() == Some(id)
            {
                self.entries.insert(root.into(), Watch::Settled(request.clone()));
            }
            self.snapshots.insert(root.into(), value);
        }
        if moved { self.prune(); }
        changed || moved
    }

    fn poll_requests(&mut self, wake: Option<&rune::Waker>) -> bool {
        let mut changed = false;
        for (key, (_, id)) in &self.snapshots {
            let Some(id) = id else { continue };
            let watch = self.entries.entry(key.clone()).or_default();
            if let Watch::Loading(replies, _) = watch {
                let event = match replies.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => continue,
                    Err(mpsc::TryRecvError::Disconnected) => Event::Failed,
                };
                changed |= watch.step(event);
            }
            if self.workers.len() + self.startup.running() >= WORKERS || self.workers.contains_key(key) { continue; }
            let mut search = match watch {
                Watch::NextPage(search, _) => std::mem::take(search),
                Watch::Due => Search::default(),
                _ => continue,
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
                    Err(()) => Event::Failed,
                };
                drop(send.send(reply));
                drop(worker);
                if let Some(w) = wake { w(); }
            }).is_ok() {
                self.workers.insert(key.clone(), token);
            } else {
                changed |= watch.step(Event::Failed);
            }
        }
        changed
    }
}
