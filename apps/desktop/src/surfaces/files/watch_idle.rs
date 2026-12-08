//! Reconcile open-file subscriptions with the same window-local demand as checkout watches.
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use opencode_kernel::{KernelBuilder, Slot};
use opencode_kit::servers::ServerKey;
use rune::Tx;

use super::FilesHost;
use crate::App;
use crate::session::agents::{checkout_tabs, watch_activity::ACTIVITY};
use crate::servers::runtime;

#[derive(Clone, Copy, PartialEq)]
struct Inputs {
    activity: u64,
    panels: u64,
    checkout: u64,
    owners: u64,
    route: u64,
    sessions: u64,
}

// Side-panel strips use bare session IDs. Record the server of each explicitly opened
// path and the routed documents using it. A child can share a strip yet read from its own directory.
type Owners = HashMap<(String, String), HashMap<ServerKey, HashSet<String>>>;
static OWNERS: Slot<Owners> = Slot::new();

pub(super) fn opened(s: &mut App, sid: &str, path: &str) {
    let owner = runtime::active(s).clone();
    let strip = s.panel_root(sid).to_owned();
    let key = (strip, path.to_owned());
    if !s.kernel.slots.untracked(&OWNERS).get(&key).and_then(|servers| servers.get(&owner)).is_some_and(|docs| docs.contains(sid)) {
        s.kernel.slots.get_mut(&OWNERS).entry(key).or_default().entry(owner).or_default().insert(sid.to_owned());
    }
}

pub(super) fn owns(s: &App, server: &ServerKey, sid: &str, path: &str) -> bool {
    let strip = if server == runtime::active(s) { s.panel_root(sid) } else { sid };
    let key = (strip.to_owned(), path.to_owned());
    if let Some(owners) = s.kernel.slots.get(&OWNERS).get(&key) { return owners.get(server).is_some_and(|docs| docs.contains(sid)); }
    // Restored strips predate ownership metadata. Bind to the displayed session when
    // available, or its known tab/server, until the user opens this path elsewhere.
    restored_owner(s, strip).as_ref() == Some(server)
}

fn restored_owner(s: &App, sid: &str) -> Option<ServerKey> {
    if let crate::Route::Session { id, server } = &*s.route
        && (id == sid || (server == runtime::active(s) && s.panel_root(id) == sid)) {
        return Some(server.clone());
    }
    let candidate = runtime::session_server_key(s, sid)?;
    for key in s.checkout.keys().into_iter().filter(|key| *key != candidate) {
        let known = if key == *runtime::active(s) {
            s.session(sid).is_some()
        } else {
            runtime::with_parked_session_data(s, &key, |sessions, _| sessions.iter().any(|session| session.id == sid)).unwrap_or(false)
        };
        if known || s.tabs.iter().any(|t| t.server == key && t.id == sid) { return None; }
    }
    Some(candidate)
}

static STAMP: Slot<Cell<Option<Inputs>>> = Slot::new();

pub(super) fn eligible(s: &App, sid: &str) -> Option<bool> {
    let key = runtime::active(s);
    checkout_tabs::local_tab(s, key).then(|| s.kernel.slots.untracked(&ACTIVITY).borrow().eligible(key, s.panel_root(sid)))
}

pub(super) fn register(builder: &mut KernelBuilder<App>) {
    builder.register_slot(&STAMP);
    builder.register_slot(&OWNERS);
    builder.schedule(crate::tick::stage::INGEST_STREAM, "files.idle_watches", poll).after("watch_activity.poll");
}

fn poll(s: &mut App, _: f64, _: &mut Tx) -> bool {
    let inputs = Inputs {
        activity: s.kernel.slots.untracked(&ACTIVITY).borrow().revision(),
        panels: s.kernel.slots.version(&crate::panels::SIDE),
        checkout: s.checkout.version(),
        owners: s.kernel.slots.version(&OWNERS),
        route: rune::Tracked::version(&s.route),
        sessions: rune::Tracked::version(&s.sessions),
    };
    if s.kernel.slots.untracked(&STAMP).replace(Some(inputs)) == Some(inputs) { return false; }
    let mut paths = HashMap::<_, HashSet<_>>::new();
    for (sid, path) in s.all_open_file_tabs() {
        paths.entry(sid).or_default().insert(path);
    }
    let saved = s.kernel.slots.untracked(&OWNERS);
    let expired = saved.keys().any(|(sid, path)| !paths.get(sid).is_some_and(|open| open.contains(path)));
    let restored: Vec<_> = paths.iter().flat_map(|(sid, files)| files.iter().filter_map(|path| {
        let key = (sid.clone(), path.clone());
        if saved.contains_key(&key) { return None; }
        Some((key, restored_owner(s, sid)?))
    })).collect();
    if expired || !restored.is_empty() {
        let saved = s.kernel.slots.get_mut(&OWNERS);
        saved.retain(|(sid, path), _| paths.get(sid).is_some_and(|open| open.contains(path)));
        for (key, owner) in restored {
            let sid = key.0.clone();
            saved.entry(key).or_default().entry(owner).or_default().insert(sid);
        }
    }
    if let Some((sid, Some(path))) = s.active_file_tab() {
        let strip = s.panel_root(&sid);
        let owns_strip = s.kernel.slots.untracked(&OWNERS).get(&(strip.to_owned(), path.clone()))
            .is_some_and(|servers| servers.contains_key(runtime::active(s)));
        if owns_strip { opened(s, &sid, &path); }
    }
    let owners = s.kernel.slots.untracked(&OWNERS);
    let activity = s.kernel.slots.untracked(&ACTIVITY).borrow();
    let mut desired = Vec::new();
    for (key, sid, dir) in activity.sessions() {
        let Some(files) = paths.get(sid) else { continue };
        let Some(server) = runtime::live_server_for_key(s, key) else { continue };
        for path in files {
            let Some(docs) = owners.get(&(sid.to_owned(), path.clone())).and_then(|servers| servers.get(key)) else { continue };
            for doc in docs {
                let directory = if doc == sid {
                    Some(dir.to_owned())
                } else if key == runtime::active(s) {
                    s.session(doc).filter(|i| i.archived().is_none() && s.panel_root(doc) == sid).map(|i| i.directory.clone())
                } else {
                    runtime::with_parked_session_data(s, key, |sessions, _| sessions.iter()
                        .find(|i| i.id == *doc && i.archived().is_none()).map(|i| i.directory.clone())).flatten()
                };
                if let Some(directory) = directory {
                    desired.push((server.clone(), directory, doc.clone(), path.clone()));
                }
            }
        }
    }
    drop(activity);
    super::watch::reconcile_local(s, desired);
    false
}
