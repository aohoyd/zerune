//! Zerune's inline composer extension. Unlike the terminal strip in
//! packages/gui-plugins/src/terminal/machine.ts, each PTY belongs to a draft.

pub(crate) mod actions;
mod machine;
mod review;
mod view;

pub(crate) use review::{before_editor, regular_chip, review_ready};
pub(crate) use view::{face, ime, stamp};

use std::cell::Cell;
use std::sync::mpsc::{self, TryRecvError};

use opencode_feature_terminal_surface::{PaintedTheme, TerminalSurfaceHost, calls::inline};
use opencode_kernel::{AppEnv, EscapeLayer, KernelBuilder, Slot};
use opencode_kit::{async_task::spawn_async, servers::ServerKey};
use rune::{Tracked, Tx};
use terminal::{CapturePhase, SessionStatus, TerminalConfig, TerminalSession};

use crate::{App, Route, servers::runtime, status_toast};
use machine::{Effect, Event, State, step};

const LIMIT: usize = 4;
pub(crate) const FOCUS: &str = "inline-terminal";
static TERMINALS: Slot<Vec<Owned>> = Slot::new();
static COMPOSER_THEME: Slot<Cell<Option<PaintedTheme>>> = Slot::new();

#[cfg(feature = "perf-monitor")]
pub(crate) fn estimated_bytes(app: &App) -> usize {
    let Some(entries) = app.kernel.slots.try_untracked(&TERMINALS) else {
        return 0;
    };
    let mut total = entries.capacity() * size_of::<Owned>();
    for item in entries {
        total += item.cwd.len()
            + item.edit.as_deref().map_or(0, str::len)
            + crate::restore::draft_key_ref(&item.route).map_or(0, str::len);
        total += match &item.state {
            State::Attached(pty, _) => {
                size_of::<inline::Attached>()
                    + pty.shell.len()
                    + pty.session().estimated_bytes()
                    + pty.session().capture_bytes()
            }
            State::Review(batch, error) => {
                batch.results.capacity() * size_of::<terminal::CapturedCommand>()
                    + batch
                        .results
                        .iter()
                        .map(|r| r.command.len() + r.output.len())
                        .sum::<usize>()
                    + batch.transcript.as_deref().map_or(0, str::len)
                    + error.as_ref().map_or(0, String::capacity)
            }
            _ => 0,
        };
    }
    total + review::estimated_bytes(app)
}

struct Owned {
    server: ServerKey,
    route: Route,
    edit: Option<Box<str>>,
    cwd: Box<str>,
    trigger: Trigger,
    surface: view::Surface,
    generation: Cell<u64>,
    state: State,
}

// packages/desktop/features/inbox/src/queue/edit.rs swaps the visible composer
// without changing its route. Delivery can also retire a parked edit.
fn editing<'a>(app: &'a App, server: &ServerKey, route: &Route) -> Option<&'a str> {
    let Route::Session { id, .. } = route else {
        return None;
    };
    app.kernel
        .slots
        .try_untracked(&crate::queue::QUEUE_OPS)?
        .for_server(server)
        .get(id)?
        .editing()
}

pub(crate) fn locks_edit(app: &App, session: &str) -> bool {
    app.kernel
        .slots
        .try_untracked(&TERMINALS)
        .is_some_and(|entries| {
            entries.iter().any(|t| {
                matches!(&t.route, Route::Session { id, .. } if id == session)
                    && runtime::same_peer_key(&t.server, app.checkout.active_untracked())
            })
        })
}

impl Owned {
    fn owns_edit(&self, app: &App) -> bool {
        self.edit.as_deref() == editing(app, &self.server, &self.route)
    }

    fn on_route(&self, app: &App) -> bool {
        self.route == *app.route && runtime::same_peer_key(&self.server, runtime::active(app))
    }

    fn current(&self, app: &App) -> bool {
        self.on_route(app) && self.owns_edit(app)
    }

    fn keep(&self, app: &App, current: bool) -> bool {
        if current {
            return app.allows_terminal_input()
                && match &self.route {
                    Route::Draft(_) => !app.draft_creates() && app.draft_dir() == self.cwd.as_ref(),
                    Route::Session { id, .. } => app
                        .session_untracked(id)
                        .is_none_or(|s| s.directory == self.cwd.as_ref()),
                    _ => false,
                };
        }
        let Some(id) = crate::restore::draft_key_ref(&self.route) else {
            return false;
        };
        Tracked::untracked(&app.tabs).iter().any(|t| {
            t.id == id
                && t.is_draft() == matches!(self.route, Route::Draft(_))
                && runtime::same_peer_key(&t.server, &self.server)
        })
    }
}

pub(crate) fn can_open(s: &App) -> bool {
    s.has_composer()
        && !promoting(s)
        && !active(s)
        && review::has_capacity(s)
        && !s.kernel.slots.get(&crate::add_menu::ADD_MENU).shell()
}

fn promoting(app: &App) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::session::agents::promoting_draft(app)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = app;
        false
    }
}

pub(crate) fn register(b: &mut KernelBuilder<App>) {
    b.register_slot(&TERMINALS);
    b.register_slot(&COMPOSER_THEME);
    review::register(b);
    b.register_escape_layer(
        EscapeLayer::<App>::new(
            "escape.inline_terminal",
            crate::overlays::escape_band::CHROME,
            |app| {
                active(app)
                    && !app.composer.focused
                    && session(app).is_none_or(|s| s.capture_phase().can_escape())
            },
            |app, _, tx| finish(app, tx),
        )
        .after("escape.quote"),
    );
    b.schedule(
        crate::tick::stage::REACT_PANELS,
        "inline_terminal.poll",
        |s, _, tx| poll(s, tx),
    )
    .after("terminal.poll");
}

fn current(app: &App) -> Option<&Owned> {
    app.kernel
        .slots
        .get(&TERMINALS)
        .iter()
        .find(|t| t.current(app))
}

pub(crate) fn active(app: &App) -> bool {
    current(app).is_some_and(|t| matches!(t.state, State::Opening(..) | State::Attached(..)))
}

pub(crate) fn session(app: &App) -> Option<&TerminalSession> {
    let State::Attached(pty, _) = &current(app)?.state else {
        return None;
    };
    Some(pty.session())
}

pub(crate) fn labels(app: &App) -> Option<(&str, &str)> {
    let t = current(app)?;
    let State::Attached(pty, _) = &t.state else {
        return None;
    };
    let shell = pty.shell.rsplit(['/', '\\']).next().unwrap_or(&pty.shell);
    Some((shell, &t.cwd))
}

fn workspace(app: &App) -> Result<&str, &'static str> {
    if !review::has_capacity(app) {
        return Err(opencode_i18n::t!("rune.inlineTerminal.limit"));
    }
    if cfg!(all(target_arch = "wasm32", rune_wasm_split)) {
        return Err("Inline terminals are unavailable in this browser build.");
    }
    if promoting(app)
        || !app.has_composer()
        || !app.is_checked_out_server_routed()
        || !holds_draft(app)
    {
        return Err("Wait for the workspace to open.");
    }
    if !app.allows_terminal_input() {
        return Err("This workspace is read-only.");
    }
    if app.kernel.slots.get(&TERMINALS).len() >= LIMIT {
        return Err("Return to a message in another terminal first.");
    }
    match &*app.route {
        Route::Draft(_) if app.draft_creates() => {
            Err("Create the new worktree before opening a terminal.")
        }
        Route::Draft(_) if !app.draft_dir().is_empty() => Ok(app.draft_dir()),
        Route::Session { id, .. } => app
            .session_untracked(id)
            .map(|s| s.directory.as_str())
            .filter(|d| !d.is_empty())
            .ok_or("The session folder is unavailable."),
        _ => Err("Choose a workspace folder first."),
    }
}

fn holds_draft(app: &App) -> bool {
    if app.opening.is_some() {
        return false;
    }
    let Some(id) = crate::restore::draft_key_ref(&app.route) else {
        return false;
    };
    if app.composer_holds(id) && crate::queue::owns_session_draft(app, id) {
        return true;
    }
    crate::restore::RestoreHost::route(app)
        .draft_key()
        .is_some_and(|key| app.composer_holds(&key))
}

enum Trigger {
    Bang,
    Command,
}

pub(crate) fn typed(app: &mut App, tx: &mut Tx) -> bool {
    if app.composer.text != "!"
        || app.composer.preedit().is_some()
        || app
            .kernel
            .slots
            .untracked(&crate::add_menu::ADD_MENU)
            .shell()
    {
        return false;
    }
    launch(app, tx, Trigger::Bang);
    active(app)
}

pub(crate) fn focus(app: &mut App, tx: &mut Tx) -> bool {
    if !active(app) {
        return false;
    }
    app.composer.focused = false;
    tx.focus_when_shown(FOCUS, false);
    true
}

pub(crate) fn open(app: &mut App, tx: &mut Tx) {
    launch(app, tx, Trigger::Command);
}

fn launch(app: &mut App, tx: &mut Tx, trigger: Trigger) {
    if current(app).is_some() {
        return;
    }
    if let Err(message) = start(app, tx, trigger) {
        status_toast::fail(app, "Cannot open inline terminal", message);
        app.focus_composer(tx);
    }
}

fn start(app: &mut App, tx: &mut Tx, trigger: Trigger) -> Result<(), &'static str> {
    let cwd = workspace(app)?.to_owned();
    let server = app
        .live_server_cloned()
        .ok_or("This workspace has no terminal service.")?;
    let wake = app.waker().ok_or("The window is unavailable.")?;
    #[cfg(not(target_arch = "wasm32"))]
    let local = crate::session::agents::local(app);
    #[cfg(not(target_arch = "wasm32"))]
    let shell = if local { app.env_var("SHELL") } else { None };
    #[cfg(target_arch = "wasm32")]
    let local = false;
    let sid = match &*app.route {
        Route::Session { id, .. } => id.clone(),
        _ if local => String::new(),
        _ => return Err("This workspace needs an existing session for a terminal."),
    };
    let painted = app.kernel.slots.untracked(&COMPOSER_THEME).get();
    let config = TerminalConfig {
        rows: 10,
        scrollback_lines: 2000,
        theme: app.terminal_theme(painted.map_or_else(|| app.terminal_dark_default(), |p| p.dark)),
        ..TerminalConfig::default()
    };
    let (send, receive) = mpsc::channel();
    let mut owned = Owned {
        server: runtime::active(app).clone(),
        route: (*app.route).clone(),
        edit: editing(app, runtime::active(app), &app.route).map(Into::into),
        cwd: cwd.clone().into(),
        trigger,
        surface: view::Surface::new(painted),
        generation: Cell::new(0),
        state: State::Closed,
    };
    if let Effect::Launch = step(&mut owned.state, Event::Open(receive)) {
        spawn_async("inline-terminal-open", async move {
            let result = match () {
                #[cfg(not(target_arch = "wasm32"))]
                () if local => inline::local(&cwd, shell.as_deref(), config, wake.clone()),
                () => inline::remote(server, &sid, &cwd, config, wake.clone()).await,
            };
            if send.send(result.map(Box::new)).is_ok() {
                wake();
            }
        })
        .map_err(|_| "Could not start the terminal worker.")?;
    }
    app.kernel.slots.get_mut(&TERMINALS).push(owned);
    app.focus_composer(tx);
    tx.instant();
    Ok(())
}

pub(crate) fn finish(app: &mut App, tx: &mut Tx) {
    let Some(i) = app
        .kernel
        .slots
        .get(&TERMINALS)
        .iter()
        .position(|t| t.current(app))
    else {
        return;
    };
    if let Some(session) = session(app) {
        if matches!(
            session.capture_phase(),
            CapturePhase::Running | CapturePhase::Awaiting
        ) {
            return;
        }
        let error = match session.status() {
            SessionStatus::Failed(message) => Some(message),
            _ => None,
        };
        let event = Event::Frozen(session.take_capture(), error);
        transition(app, i, event);
    }
    if holds_draft(app) {
        restore(app, i, tx);
    }
}

fn transition(app: &mut App, i: usize, event: Event) {
    let state = &mut app.kernel.slots.get_mut(&TERMINALS)[i].state;
    if let Effect::Release(previous) = step(state, event) {
        drop(previous);
    }
}

fn restore(app: &mut App, i: usize, tx: &mut Tx) {
    let mut owned = app.kernel.slots.get_mut(&TERMINALS).swap_remove(i);
    if let Effect::Restore(batch, error) = step(&mut owned.state, Event::Return) {
        // Leave the original bang in the parked draft until launch succeeds.
        if matches!(owned.trigger, Trigger::Bang)
            && app.composer.text == "!"
            && (error.is_none() || !batch.results.is_empty())
        {
            app.composer.clear();
        }
        if let Some(error) = error {
            status_toast::fail(app, "Inline terminal closed", error);
        }
        review::accept(app, batch, tx);
    }
    app.focus_composer(tx);
    tx.focus_when_shown("prompt", false);
    tx.instant();
}

pub(crate) fn clear_held_keys(app: &App) {
    if let Some(entries) = app.kernel.slots.try_untracked(&TERMINALS) {
        for t in entries {
            if let State::Attached(pty, _) = &t.state { pty.clear_held_keys(); }
        }
    }
}

fn poll(app: &mut App, tx: &mut Tx) -> bool {
    review::prune(app);
    let mut changed = false;
    for i in (0..app.kernel.slots.untracked(&TERMINALS).len()).rev() {
        let t = &app.kernel.slots.untracked(&TERMINALS)[i];
        let current = t.on_route(app);
        let lost_edit = !t.owns_edit(app);
        if lost_edit || !t.keep(app, current) {
            let mut old = app.kernel.slots.get_mut(&TERMINALS).swap_remove(i);
            if let Effect::Release(previous) = step(&mut old.state, Event::Abandon) {
                drop(previous);
            }
            if lost_edit {
                status_toast::say(app, opencode_i18n::t!("rune.inlineTerminal.editEnded"), "");
            }
            changed |= current || lost_edit;
            continue;
        }
        if current && active(app) && app.composer.focused && !app.dock_shown() {
            app.composer.focused = false;
            tx.focus_when_shown(FOCUS, false);
            changed = true;
        }
        let event = match &t.state {
            State::Opening(rx, _) => match rx.try_recv() {
                Ok(result) => Some(Event::Ready(result)),
                Err(TryRecvError::Disconnected) => {
                    Some(Event::Ready(Err("Terminal launch failed.".into())))
                }
                Err(TryRecvError::Empty) => None,
            },
            State::Attached(pty, _) => {
                if !current || tx.focused() != Some(FOCUS) {
                    pty.clear_held_keys();
                }
                let s = pty.session();
                drop(s.drain_events());
                let generation = s.generation();
                if t.generation.replace(generation) == generation {
                    continue;
                }
                match s.status() {
                    SessionStatus::Failed(error) => {
                        Some(Event::Frozen(s.take_capture(), Some(error)))
                    }
                    SessionStatus::Exited { .. } => Some(Event::Frozen(s.take_capture(), None)),
                    _ => {
                        if current {
                            app.kernel.slots.touch(&TERMINALS);
                            changed = true;
                        }
                        None
                    }
                }
            }
            _ => None,
        };
        if let Some(event) = event {
            transition(app, i, event);
            changed |= current;
        }
        if current
            && matches!(
                app.kernel.slots.untracked(&TERMINALS)[i].state,
                State::Review(..)
            )
            && holds_draft(app)
        {
            restore(app, i, tx);
            changed = true;
        }
    }
    changed
}
