//! Account allowance is shared across windows and conversations using the same local CLI.
use std::collections::HashMap;
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use opencode_kernel::Slot;
use opencode_kit::model::SessionInfo;
use rune::{Tx, WakeKey};
use serde::Deserialize;
use serde_json::Value;

use super::{Harness, STATE, connection, owns, owns_or_fixture};
use crate::App;

#[derive(Clone, Deserialize, PartialEq)]
pub(crate) struct Window {
    pub label: String,
    pub used: f64,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Reply {
    windows: Vec<Window>,
    retry_after: Option<u64>,
    login: Option<String>,
    still_blocked: bool,
}

#[derive(Clone)]
struct Cooldown {
    login: Option<String>,
    until: Instant,
}

#[derive(Default)]
enum Probe {
    #[default]
    Idle,
    Reading { listeners: Vec<rune::Waker>, cooldown: Option<Cooldown>, windows: Vec<Window> },
    Ready(Vec<Window>, Instant),
    Backoff(Cooldown),
}

enum Event {
    Read {
        refresh: bool,
        wake: Option<rune::Waker>,
        now: Instant,
    },
    Received(Reply, Instant),
}

enum Effect {
    None,
    Start(Option<String>),
    Notify(Vec<rune::Waker>),
}

impl Probe {
    fn step(&mut self, event: Event) -> Effect {
        match event {
            Event::Read { refresh, wake, now } => {
                let cooldown = match self {
                    Self::Reading { listeners, .. } => {
                        if let Some(w) = wake
                            && !listeners.iter().any(|old| Arc::ptr_eq(old, &w))
                        {
                            listeners.push(w);
                        }
                        return Effect::None;
                    }
                    Self::Ready(_, until) if !refresh && now < *until => return Effect::None,
                    Self::Backoff(wait) if now < wait.until => {
                        if !refresh {
                            return Effect::None;
                        }
                        Some(wait.clone())
                    }
                    _ => None,
                };
                let blocked = cooldown.as_ref().and_then(|wait| wait.login.clone());
                let windows = match self {
                    Self::Ready(windows, _) => std::mem::take(windows),
                    _ => Vec::new(),
                };
                *self = Self::Reading { listeners: wake.into_iter().collect(), cooldown, windows };
                Effect::Start(blocked)
            }
            Event::Received(reply, now) => {
                let Self::Reading { listeners, cooldown, .. } = self else {
                    return Effect::None;
                };
                let wake = Effect::Notify(std::mem::take(listeners));
                *self = if let Some(wait) = cooldown.take().filter(|_| reply.still_blocked) {
                    Self::Backoff(wait)
                } else if reply.windows.is_empty() {
                    let delay = Duration::from_secs(reply.retry_after.unwrap_or(60).max(1));
                    Self::Backoff(Cooldown {
                        login: reply.login,
                        until: now
                            .checked_add(delay)
                            .unwrap_or(now + Duration::from_secs(86400)),
                    })
                } else {
                    Self::Ready(reply.windows, now + Duration::from_secs(120))
                };
                wake
            }
        }
    }
}

static PROBES: LazyLock<Mutex<HashMap<&'static str, Probe>>> = LazyLock::new(Default::default);
pub(super) static WINDOWS: Slot<HashMap<&'static str, Vec<Window>>> = Slot::new();

pub(crate) fn load_fixture(app: &mut App, allowances: &serde_json::Value) {
    let store = app.kernel.slots.get_mut(&WINDOWS);
    store.clear();
    for harness in ["codex", "claude-code"] {
        if let Some(value) = allowances.get(harness)
            && let Ok(windows) = Vec::<Window>::deserialize(value)
        {
            store.insert(harness, windows);
        }
    }
}

pub(super) fn apply_context(app: &mut App, id: &str, event: &Value) {
    if let Some(i) = app.session_index(id) {
        let (tokens, window) = context(&app.sessions[i]);
        let next = (event["tokens"].as_u64().or(tokens), event["window"].as_u64().or(window));
        if next != (tokens, window) {
            app.write_session_meta_at(i, |info| {
                let cold = info.cold.get_or_insert_with(Default::default);
                cold.rare.get_or_insert_with(Default::default).context_usage = next;
            });
        }
    }
}

pub(crate) fn context(info: &SessionInfo) -> (Option<u64>, Option<u64>) {
    info.cold.as_ref().and_then(|c| c.rare.as_ref()).map(|r| r.context_usage).unwrap_or_default()
}

pub(crate) fn windows<'a>(app: &'a App, info: &SessionInfo) -> Option<&'a [Window]> {
    if !owns_or_fixture(app, &info.id) || !matches!(info.agent.as_str(), "codex" | "claude-code")
    {
        return None;
    }
    Some(
        app.kernel
            .slots
            .get(&WINDOWS)
            .get(info.agent.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default(),
    )
}

pub(crate) fn version(app: &App) -> u64 {
    app.kernel.slots.version(&WINDOWS)
}

fn read(harness: &'static str, blocked: Option<String>) {
    let reply = connection::executable()
        .and_then(|exe| {
            Command::new(exe)
                .args(["usage", harness])
                .args(blocked)
                .output()
                .ok()
        })
        .filter(|out| out.status.success())
        .and_then(|out| serde_json::from_slice(&out.stdout).ok())
        .unwrap_or_default();
    let effect = PROBES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(harness)
        .or_default()
        .step(Event::Received(reply, Instant::now()));
    if let Effect::Notify(listeners) = effect {
        for wake in listeners {
            wake();
        }
    }
}

pub(super) fn poll(app: &mut App, tx: &mut Tx) -> bool {
    let session = app
        .active_session_id()
        .filter(|id| owns(app, id))
        .and_then(|id| {
            let harness = Harness::parse(&app.session(id)?.agent)?;
            (harness != Harness::OpenCode).then(|| (id, harness.id()))
        });
    let previous = app.kernel.slots.untracked(&STATE).usage_session.as_ref();
    let refresh = previous.map(|(id, harness)| (id.as_str(), *harness)) != session;
    let harness = session.map(|(_, harness)| harness);
    if refresh {
        let next = session.map(|(id, h)| (id.to_owned(), h));
        app.kernel.slots.get_mut(&STATE).usage_session = next;
    }
    let Some(harness) = harness else {
        return false;
    };
    request(app, tx, harness, refresh)
}

pub(super) fn completed(app: &mut App, tx: &mut Tx, session: &str) {
    if let Some(h) = app.session(session).and_then(|s| Harness::parse(&s.agent))
        && h != Harness::OpenCode
    {
        request(app, tx, h.id(), true);
    }
}

fn request(app: &mut App, tx: &mut Tx, harness: &'static str, refresh: bool) -> bool {
    let now = Instant::now();
    let mut probes = PROBES.lock().unwrap_or_else(PoisonError::into_inner);
    let probe = probes.entry(harness).or_default();
    let effect = probe.step(Event::Read {
        refresh,
        now,
        wake: (*app.waker).clone(),
    });
    let (windows, deadline): (&[Window], _) = match probe {
        Probe::Ready(windows, until) => (windows, Some(*until)),
        Probe::Reading { windows, .. } => (windows, None),
        Probe::Backoff(wait) => (&[], Some(wait.until)),
        Probe::Idle => (&[], None),
    };
    let changed = app
        .kernel
        .slots
        .untracked(&WINDOWS)
        .get(harness)
        .map(Vec::as_slice)
        .unwrap_or_default()
        != windows;
    if changed {
        app.kernel
            .slots
            .get_mut(&WINDOWS)
            .insert(harness, windows.to_vec());
    }
    drop(probes);
    // A background completion can refresh the other provider independently.
    let key = match harness {
        "codex" => WakeKey::new(u64::from_be_bytes(*b"ag-codex")),
        _ => WakeKey::new(u64::from_be_bytes(*b"ag-clau0")),
    };
    if let Some(at) = deadline {
        tx.wake_at_key(key, tx.clock() + at.saturating_duration_since(now).as_secs_f64());
    } else if matches!(effect, Effect::Start(_)) {
        tx.cancel_wake(key);
    }
    if let Effect::Start(blocked) = effect {
        std::thread::spawn(move || read(harness, blocked));
    }
    changed
}

pub(crate) fn codex_context(id: &str, part: &str, current: &dyn Fn() -> bool) -> Option<Value> {
    let path = connection::database()?;
    connection::query_while(
        &["codex-context".as_ref(), path.as_os_str(), id.as_ref(), part.as_ref()],
        Duration::from_secs(8),
        current,
    )
}
