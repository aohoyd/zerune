//! Native harness usage fields in the plugin session snapshot.

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use opencode_plugin_runtime::js::{Completer, Data, arg_str, async_method, json_into_data};
use opencode_plugin_spec as spec;
use opencode_kit::model::SessionInfo;

use crate::App;
use crate::session::agents::usage::{self, Window};

struct Usage<'a> {
    tokens: Option<u64>,
    window: Option<u64>,
    allowances: &'a [Window],
}

fn read<'a>(app: &'a App, info: &SessionInfo) -> Option<Usage<'a>> {
    let allowances = usage::windows(app, info)?;
    let (tokens, window) = usage::context(info);
    Some(Usage {
        tokens,
        window,
        allowances,
    })
}

pub(super) fn hash(app: &App, info: &SessionInfo, h: &mut impl Hasher) {
    if let Some(usage) = read(app, info) {
        (usage.tokens, usage.window).hash(h);
        usage.allowances.len().hash(h);
        for window in usage.allowances {
            (&window.label, window.used.to_bits()).hash(h);
        }
    }
}

pub(super) fn write(s: &mut spec::Session, app: &App, info: &SessionInfo) {
    let Some(usage) = read(app, info) else { return };
    s.context_tokens = usage.tokens.map(|n| n as f64);
    s.context_window = usage.window.map(|n| n as f64);
    s.allowances = Some(usage.allowances.iter().map(|w| {
        let mut row = spec::AllowanceWindow::default();
        row.label = w.label.clone();
        row.used = w.used;
        row
    }).collect());
}

struct Read {
    id: String,
    part: String,
    done: Completer,
}

// Each lane owns at most one worker. Replacing Reading drops the child's ticket.
enum State {
    Idle,
    Queued(Read),
    Reading { _ticket: Arc<()> },
    Stopping,
}

enum Event { Submit(Read), Cancel, Poll }
enum Effect { Start, Discard(Completer), Run(Read, Weak<()>), None }

fn step(lane: &Mutex<State>, event: Event) -> Effect {
    let mut state = lane.lock().unwrap_or_else(PoisonError::into_inner);
    match event {
        Event::Poll => {
            let State::Queued(read) = std::mem::replace(&mut *state, State::Idle) else {
                return Effect::None;
            };
            let ticket = Arc::new(());
            let weak = Arc::downgrade(&ticket);
            *state = State::Reading { _ticket: ticket };
            Effect::Run(read, weak)
        }
        Event::Cancel if matches!(*state, State::Idle) => Effect::None,
        event => {
            let next = if let Event::Submit(read) = event { State::Queued(read) } else { State::Stopping };
            match std::mem::replace(&mut *state, next) {
                State::Idle => Effect::Start,
                State::Queued(read) => Effect::Discard(read.done),
                State::Reading { .. } | State::Stopping => Effect::None,
            }
        }
    }
}

fn schedule(lane: &Arc<Mutex<State>>, event: Event) {
    match step(lane, event) {
        Effect::Start => {
            let lane = Arc::downgrade(lane);
            opencode_plugin_runtime::tasks::run(move || {
                while let Some(lane) = lane.upgrade() {
                    let Effect::Run(read, ticket) = step(&lane, Event::Poll) else { break };
                    drop(lane);
                    let current = || ticket.strong_count() != 0;
                    let value = usage::codex_context(&read.id, &read.part, &current);
                    read.done.complete(value.filter(|_| current()).map_or(Data::Nil, json_into_data));
                }
            });
        }
        Effect::Discard(done) => { done.complete(Data::Nil); }
        _ => {}
    }
}

/// Only the built-in Context panel and its trusted override can read saved prompts.
/// Resolve ownership on the UI thread and leave disk access and tokenization to the sidecar.
pub(super) fn attach_context(
    ctx: &mut super::HostCtx<'_>,
    obj: super::Val,
    vmx: &super::Vmx,
    window: bool,
) -> super::JsResult<()> {
    if !window || !vmx.half.is_builtin_or_override("context") { return Ok(()); }
    let summary = Arc::new(Mutex::new(State::Idle));
    let preview = Arc::new(Mutex::new(State::Idle));
    let (stop_summary, stop_preview) = (summary.clone(), preview.clone());
    super::method(ctx, obj, "CancelCodexContext", move |ctx, args| {
        if arg_str(ctx, args, 0)? == "all" { schedule(&stop_summary, Event::Cancel); }
        schedule(&stop_preview, Event::Cancel);
        Ok(super::Val::UNDEFINED)
    });
    async_method(ctx, obj, "CodexContextAsync", move |ctx, args, done| {
        let id = arg_str(ctx, args, 0)?;
        let part = arg_str(ctx, args, 1)?;
        super::with_app("Sessions.CodexContextAsync", |app| {
            // A staged rewind can precede its entry in the sidecar journal.
            if !crate::session::agents::owns(app, &id)
                || !app.session(&id).is_some_and(|s| s.agent.as_str() == "codex" && s.revert().is_none())
                || !(part.is_empty() || (part.len() == 32 && part.bytes().all(|b| b.is_ascii_hexdigit())))
            {
                done.complete(Data::Nil);
                return Ok(());
            }
            let lane = if part.is_empty() { &summary } else { &preview };
            schedule(lane, Event::Submit(Read { id, part, done }));
            Ok(())
        })
    })
}
