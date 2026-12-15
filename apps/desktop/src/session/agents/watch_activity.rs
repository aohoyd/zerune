//! Window-local demand for filesystem subscriptions. Session transport stays live while idle.
use std::{cell::RefCell, collections::HashMap};

use opencode_kernel::Slot;
use opencode_kit::servers::ServerKey;
use rune::{Tracked, Tx};

use crate::{App, Route};
use crate::layout_state::TabLayout;

pub(crate) static ACTIVITY: Slot<RefCell<Activity>> = Slot::new();
const GRACE_SECONDS: f64 = 300.0;
const DEADLINE_WAKE: rune::WakeKey = rune::WakeKey::new(u64::from_be_bytes(*b"fs-watch"));

#[derive(Clone, Copy, Default)]
enum State {
    #[default]
    Idle,
    Awake,
    CoolingDown(f64),
}

enum Event {
    ViewedOrWorking,
    HiddenAndQuiet,
    Deadline,
}

impl State {
    fn step(&mut self, event: Event, now: f64) {
        match (*self, event) {
            (_, Event::ViewedOrWorking) => *self = Self::Awake,
            (Self::Awake, Event::HiddenAndQuiet) => *self = Self::CoolingDown(now + GRACE_SECONDS),
            (Self::CoolingDown(deadline), Event::Deadline) if now >= deadline => *self = Self::Idle,
            _ => {}
        }
    }

    fn eligible(self) -> bool { !matches!(self, Self::Idle) }
}

type Sessions = HashMap<ServerKey, HashMap<String, (State, String)>>;

#[derive(Default)]
pub(crate) struct Activity {
    sessions: Sessions,
    inputs: Option<Inputs>,
    deadline: Option<f64>,
    revision: u64,
}

impl Activity {
    pub(crate) fn eligible(&self, server: &ServerKey, id: &str) -> bool {
        self.sessions.get(server).and_then(|sessions| sessions.get(id)).is_some_and(|(s, _)| s.eligible())
    }

    pub(crate) fn sessions(&self) -> impl Iterator<Item = (&ServerKey, &str, &str)> {
        self.sessions.iter().flat_map(|(server, sessions)| sessions.iter().filter_map(move |(id, (state, dir))| {
            state.eligible().then_some((server, id.as_str(), dir.as_str()))
        }))
    }

    pub(crate) fn revision(&self) -> u64 { self.revision }
}

type Stamp = (u64, u64);
fn stamp<T>(cell: &Tracked<T>) -> Stamp { (Tracked::id(cell), Tracked::version(cell)) }

#[derive(PartialEq)]
struct Inputs {
    tabs: Stamp,
    route: Stamp,
    sessions: Stamp,
    running: Stamp,
    pending: Stamp,
    requests: Stamp,
    source: Stamp,
    inbox: Stamp,
    checkout: u64,
    sidecar: u64,
    permission: u64,
    plans: u64,
    projects: Stamp,
    settings: Stamp,
    settings_open: bool,
    layout: TabLayout,
}

pub(super) fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    let inputs = Inputs {
        tabs: stamp(&s.tabs),
        route: stamp(&s.route),
        sessions: stamp(&s.sessions),
        running: stamp(&s.running),
        pending: stamp(&s.pending),
        requests: stamp(&s.requests),
        source: stamp(&s.source),
        inbox: stamp(s.sidebar_inbox.state_tracked()),
        checkout: s.checkout.version(),
        sidecar: crate::servers::runtime::sidecar_stamp(),
        permission: s.kernel.slots.version(&crate::permission::PERMISSION_SENT),
        plans: s.kernel.slots.version(&crate::surfaces::plan_review::REVIEWS),
        projects: stamp(&s.projects),
        settings: stamp(&s.settings),
        settings_open: s.settings_open(),
        layout: s.tab_layout(),
    };
    let mut activity = s.kernel.slots.untracked(&ACTIVITY).borrow_mut();
    if activity.inputs.as_ref() == Some(&inputs) && activity.deadline.is_none_or(|due| now < due) {
        return false;
    }
    let here = crate::servers::runtime::active(s);
    let viewed = match &*s.route {
        Route::Session { id, server } if !inputs.settings_open && server == here => Some((id.as_str(), s.panel_root(id))),
        _ => None,
    };
    let mut next = Sessions::new();
    let mut deadline: Option<f64> = None;
    let mut changed = false;
    let mut observe = |server: &ServerKey, id: &str, dir: &str, working: bool| {
        if next.get(server).is_some_and(|items| items.contains_key(id)) { return; }
        let shown = server == here && viewed.is_some_and(|(page, root)| page == id || root == id);
        let previous = activity.sessions.get_mut(server).and_then(|sessions| sessions.remove(id));
        if !shown && !working && previous.is_none() { return; }
        let (mut state, old_dir) = previous.unwrap_or_default();
        let before = state.eligible();
        state.step(if shown || working { Event::ViewedOrWorking } else { Event::HiddenAndQuiet }, now);
        state.step(Event::Deadline, now);
        changed |= before != state.eligible() || (state.eligible() && dir != old_dir);
        if state.eligible() {
            if let State::CoolingDown(due) = state {
                deadline = Some(deadline.map_or(due, |current| current.min(due)));
            }
            next.entry(server.clone()).or_default().insert(id.to_owned(), (state, dir.to_owned()));
        }
    };
    for tab in s.tabs.iter() {
        let Some(dir) = super::startup_candidates::tab_directory(s, tab) else { continue };
        let working = if &tab.server == here {
            let root = s.root_of(&tab.id);
            s.has_live_family(root) && s.family_requests(root) == (None, None)
        } else {
            s.checkout.watch_working(&tab.server, &tab.id)
        } && !crate::surfaces::plan_review::pending_on(s, &tab.server, &tab.id);
        observe(&tab.server, &tab.id, &dir, working);
    }
    // A delegated chat can use its parent's strip tab while reviewing its own
    // checkout. Track the routed directory even when Projects is hidden.
    if let Some((id, _)) = viewed
        && super::checkout_tabs::local_tab(s, here)
        && let Some(info) = s.session_untracked(id)
        && info.parent.is_some() && info.archived().is_none()
    {
        observe(here, id, &info.directory, false);
    }
    // Inbox navigation opens pages without adding strip tabs (inbox-model.ts:407-409).
    if s.nav_surface() != crate::tabs::actions::NavSurface::Tabs {
        s.for_each_local_inbox_watch_session(|server, session, working| observe(server, &session.id, &session.directory, working));
    }
    // Entries left behind belonged to closed or archived sessions.
    changed |= activity.sessions.values().any(|sessions| !sessions.is_empty());
    activity.sessions = next;
    activity.inputs = Some(inputs);
    if deadline != activity.deadline {
        match deadline {
            Some(due) => tx.wake_at_key(DEADLINE_WAKE, due),
            None => tx.cancel_wake(DEADLINE_WAKE),
        }
    }
    activity.deadline = deadline;
    if changed { activity.revision = activity.revision.wrapping_add(1); }
    drop(activity);
    if changed { s.kernel.slots.touch(&ACTIVITY); }
    changed
}
