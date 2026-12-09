use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Weak, mpsc};
use opencode_kit::client::Server;
use crate::FilesHost;
use super::{open_tabs, reload};

pub(super) fn managed(host: &dyn FilesHost, sid: &str, path: &str) -> bool {
    host.files_watch_eligible(sid).is_some() && matches!(super::parse_watch_path(path), Some(super::WatchPath::Workspace(_)))
}

fn directory(host: &dyn FilesHost, sid: &str, path: &str) -> Option<String> {
    managed(host, sid, path).then(|| super::target(host, sid, path).map(|(_, dir, _)| dir)).flatten()
}

pub(super) fn held(host: &dyn FilesHost, sid: &str, server: &Server, dir: &str, path: &str) -> bool {
    host.files_untracked().leases.held.get(&address(server, dir, path)).is_some_and(|h| h.holders.contains_key(sid))
}
mod dispatch;

/// Physical address of a server watch. A window can have sessions on several servers.
#[derive(Clone, Hash, Eq, PartialEq)]
struct Address {
    base: String,
    directory: String,
    path: String,
}

struct Held {
    server: Server,
    holders: BTreeMap<String, Arc<Registration>>,
    managed: bool,
}

struct Registration {
    key: Address,
    sid: String,
    ready: mpsc::Sender<Weak<Self>>,
    wake: Option<rune::Waker>,
}

impl Registration {
    fn confirm(self: &Arc<Self>) {
        if self.ready.send(Arc::downgrade(self)).is_ok() && let Some(wake) = &self.wake { wake(); }
    }
}

pub struct Watches {
    held: HashMap<Address, Held>,
    confirmations: (mpsc::Sender<Weak<Registration>>, mpsc::Receiver<Weak<Registration>>),
}

impl Default for Watches {
    fn default() -> Self {
        Self { held: HashMap::new(), confirmations: mpsc::channel() }
    }
}

/// A change between the wake read and server registration has no filesystem event.
/// Refresh the live document after registration, or mark its cached contents stale.
pub(crate) fn poll_registered(host: &mut dyn FilesHost) {
    while let Ok(weak) = host.files_untracked().leases.confirmations.1.try_recv() {
        let Some(reg) = weak.upgrade() else { continue };
        let key = &reg.key;
        let sid = &reg.sid;
        let pane = host.files_untracked();
        if !pane.leases.held.get(key).and_then(|h| h.holders.get(sid)).is_some_and(|r| Arc::ptr_eq(r, &reg))
            || !pane.sessions.get(sid).is_some_and(|w| w.docs.contains_key(&key.path)) {
            continue;
        }
        let visible = host.files_watch_eligible(sid) == Some(true)
            && host.live_server().is_some_and(|server| server.base == key.base)
            && host.session_directory(sid) == Some(key.directory.as_str())
            && host.active_file_tab().is_some_and(|(id, path)| id == *sid && path.as_deref() == Some(&key.path));
        if visible {
            reload(host, sid, &key.path);
        } else {
            host.files_mut().reads.outdate(sid, &key.path);
        }
    }
}

impl Drop for Watches {
    fn drop(&mut self) {
        for (key, held) in self.held.drain() {
            dispatch::send(&held.server, key, dispatch::Event::Release, None);
        }
    }
}

fn address(server: &Server, directory: &str, path: &str) -> Address {
    Address { base: server.base.clone(), directory: directory.to_owned(), path: path.to_owned() }
}

#[derive(Clone, Copy, PartialEq)]
enum Reason { Reconcile, Show, Reconnect }

fn acquire(pane: &mut crate::FilesPane, server: &Server, key: Address, sid: &str, managed: bool, reason: Reason) {
    let watches = &mut pane.leases;
    let held = watches.held.entry(key.clone()).or_insert_with(|| Held {
        server: server.clone(), holders: BTreeMap::new(), managed,
    });
    let first = held.holders.is_empty();
    let new_owner = !held.holders.contains_key(sid);
    let registration = held.holders.entry(sid.to_owned()).or_insert_with(|| Arc::new(Registration {
        key: key.clone(), sid: sid.to_owned(), ready: watches.confirmations.0.clone(), wake: pane.waker.clone(),
    }));
    let notice = (managed && (new_owner || reason == Reason::Reconnect)).then(|| Arc::downgrade(registration));
    let event = if first { dispatch::Event::Acquire } else { dispatch::Event::Renew };
    if first || notice.is_some() || reason != Reason::Reconcile {
        dispatch::send(server, key, event, notice);
    }
}

/// A file opened or became visible. Refresh its lease even if already held.
pub fn watch(host: &mut dyn FilesHost, sid: &str, path: &str) -> bool {
    watch_for(host, sid, path, Reason::Show)
}

fn watch_for(host: &mut dyn FilesHost, sid: &str, path: &str, reason: Reason) -> bool {
    if !host.files_watch_owns_path(sid, path) { return false; }
    let managed = host.files_watch_eligible(sid);
    if managed == Some(false) { return false; }
    let Some(dir) = directory(host, sid, path) else { return false };
    let Some(server) = host.live_server().cloned() else { return false };
    acquire(host.files_mut(), &server, address(&server, &dir, path), sid, managed.is_some(), reason);
    true
}

fn release(pane: &mut crate::FilesPane, key: &Address, sid: &str) {
    let Some(held) = pane.leases.held.get_mut(key) else { return };
    held.holders.remove(sid);
    if held.holders.is_empty() {
        let held = pane.leases.held.remove(key).unwrap();
        dispatch::send(&held.server, key.clone(), dispatch::Event::Release, None);
    }
}

pub fn unwatch(host: &mut dyn FilesHost, sid: &str, path: &str) {
    let Some(dir) = directory(host, sid, path) else { return };
    let Some(server) = host.live_server() else { return };
    let key = address(server, &dir, path);
    release(host.files_mut(), &key, sid);
}

/// Called after window-wide reclamation establishes that no server retains this session ID.
pub fn forget_session(host: &mut dyn FilesHost, sid: &str) {
    let pane = host.files_mut();
    pane.prune_dead_shared_dirs();
    pane.forget_video_auth_session(sid);
    let held: Vec<_> = pane.leases.held.iter().filter(|(_, h)| h.holders.contains_key(sid)).map(|(k, _)| k.clone()).collect();
    for key in held { release(pane, &key, sid); }
}

/// Reconcile local open-file holders, using the owning server even for a parked session.
/// Acquire first so that transferring a shared file never drops its physical watch.
pub fn reconcile_local(host: &mut dyn FilesHost, desired: Vec<(Server, String, String, String)>) {
    let shown = host.active_file_tab();
    let mut refresh = None;
    let mut wanted = HashSet::new();
    for (server, dir, sid, path) in desired {
        if path.is_empty() || dir.is_empty() || crate::data::is_outside(&path) { continue; }
        let key = address(&server, &dir, &path);
        if !host.files_untracked().leases.held.get(&key).is_some_and(|h| h.holders.contains_key(&sid)) {
            acquire(host.files_mut(), &server, key.clone(), &sid, true, Reason::Reconcile);
            if shown.as_ref().is_some_and(|(s, p)| s == &sid && p.as_ref() == Some(&path))
                && host.live_server().is_some_and(|s| s.base == server.base)
                && host.files().reads.stale(&sid, &path)
            {
                refresh = Some((sid.clone(), path));
            }
        }
        wanted.insert((key, sid));
    }
    let mut remove = Vec::new();
    for (key, held) in &host.files_untracked().leases.held {
        if held.managed {
            for sid in held.holders.keys() {
                let owner = (key.clone(), sid.clone());
                if !wanted.contains(&owner) { remove.push(owner); }
            }
        }
    }
    for (key, sid) in remove {
        let pane = host.files_mut();
        if pane.sessions.get(&sid).is_some_and(|w| w.docs.contains_key(&key.path)) {
            // A read started under the old lease may finish after a rapid wake.
            pane.reads.clear(&sid, &key.path);
            pane.reads.outdate(&sid, &key.path);
        }
        release(pane, &key, &sid);
    }
    if let Some((sid, path)) = refresh { reload(host, &sid, &path); }
}

/// Renew the reconnecting server’s eligible watches. Remote sessions retain active-only renewal.
pub(super) fn renew(host: &mut dyn FilesHost) {
    let active = host.active_session_id().map(str::to_owned);
    let mut renew: HashSet<_> = open_tabs(host).into_iter().collect();
    if let Some(server) = host.live_server() {
        let mut retired = Vec::new();
        for (key, held) in &host.files_untracked().leases.held {
            if key.base != server.base { continue; }
            for sid in held.holders.keys() {
                if held.managed {
                    // A shared tab strip lists its root. Its routed children can own
                    // documents and leases in different directories.
                    renew.insert((sid.clone(), key.path.clone()));
                } else if active.as_ref() != Some(sid) {
                    retired.push((key.clone(), sid.clone()));
                }
            }
        }
        for (key, sid) in retired { release(host.files_mut(), &key, &sid); }
    }
    for (sid, path) in renew {
        if host.files_watch_eligible(&sid).unwrap_or(active.as_ref() == Some(&sid)) {
            watch_for(host, &sid, &path, Reason::Reconnect);
        }
    }
}
