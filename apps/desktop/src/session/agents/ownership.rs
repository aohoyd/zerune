//! All windows share the local journal. Resolve restored tabs before routing their first read.
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, RwLock};

use serde::Deserialize;

#[derive(Default, Deserialize)]
pub(super) struct Snapshot {
    journals: HashSet<String>,
    children: HashMap<String, String>,
}

enum Index {
    AwaitingSnapshot(Snapshot),
    Ready(Snapshot),
}

enum Event<'a> {
    Connected(Snapshot),
    Created(&'a str),
    Projected { id: &'a str, journal: &'a str },
}

impl Index {
    fn contents(&self) -> &Snapshot {
        match self { Self::AwaitingSnapshot(s) | Self::Ready(s) => s }
    }

    fn step(&mut self, event: Event<'_>) {
        let known = match self { Self::AwaitingSnapshot(s) | Self::Ready(s) => s };
        match event {
            Event::Connected(mut snapshot) => {
                // A second window can deliver an older snapshot after a new
                // journal was observed. Ownership is immutable within this profile.
                snapshot.journals.extend(known.journals.drain());
                snapshot.children.extend(known.children.drain());
                *self = Self::Ready(snapshot);
            }
            Event::Created(id) => { known.journals.insert(id.into()); }
            Event::Projected { id, journal } => { known.children.insert(id.into(), journal.into()); }
        }
    }
}

static INDEX: LazyLock<RwLock<Index>> = LazyLock::new(|| RwLock::new(Index::AwaitingSnapshot(Snapshot::default())));

pub(crate) fn load_ownership() {
    // Bridge snapshots and creation events can arrive while a cold read is in flight.
    // Index::step merges them. If this read fails, a bridge snapshot retries it.
    let _ = rune::task::spawn("local-session-ownership", || {
        let Some(path) = super::connection::database() else { return };
        match path.try_exists() {
            Ok(false) => receive(Snapshot::default()),
            Ok(true) => {
                if let Some(snapshot) = super::connection::query(&["ownership".as_ref(), path.as_os_str()], std::time::Duration::from_secs(5))
                    .and_then(|v| serde_json::from_value(v).ok()) {
                    receive(snapshot);
                }
            }
            Err(_) => {}
        }
    });
}

pub(crate) fn ownership_ready() -> bool {
    matches!(*INDEX.read().unwrap(), Index::Ready(_))
}

pub(super) fn receive(snapshot: Snapshot) {
    INDEX.write().unwrap().step(Event::Connected(snapshot));
}

pub(super) fn record(id: &str) {
    INDEX.write().unwrap().step(Event::Created(id));
}

pub(super) fn record_child(id: &str, parent: &str) {
    INDEX.write().unwrap().step(Event::Projected { id, journal: parent });
}

pub fn managed(id: &str) -> bool {
    let index = INDEX.read().unwrap();
    let known = index.contents();
    known.journals.contains(id) || known.children.contains_key(id)
}

// packages/desktop/apps/desktop/src/shell/panels.rs shares the containing tab's
// strip with subagents. A delegated Rune chat has its own journal and checkout.
// Its projected agents share that journal's strip, even inside a grandparent tab.
pub(crate) fn panel_owner<'a>(app: &'a crate::App, id: &'a str) -> Option<&'a str> {
    if !super::local(app) && !matches!(*app.source, crate::Source::Fixture) {
        return None;
    }
    let index = INDEX.read().unwrap();
    let known = index.contents();
    if known.journals.contains(id) {
        return Some(id);
    }
    let parent = app.session_untracked(id).and_then(|info| info.parent.as_deref());
    if let Some(journal) = known.children.get(id) {
        return parent.filter(|parent| *parent == journal);
    }
    // Until restore identifies the routed page, keep its saved panels from
    // being permanently moved into the containing tab by adopt_child_strip.
    (matches!(*index, Index::AwaitingSnapshot(_)) && parent.is_none()).then_some(id)
}

pub(super) fn journal(id: &str) -> Option<String> {
    INDEX.read().unwrap().contents().children.get(id).cloned()
}
