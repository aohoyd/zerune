use super::{Input, Live, Run};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::HashMap;
use tokio::sync::oneshot;
use zerune_proto::UserInputAnswer;

pub(crate) const MAX_PENDING_INPUTS: usize = 64;

// packages/desktop/apps/desktop/src/shell/chrome/forms.rs resolves each form by ID.
// Several native subagents can issue blocking requests within the same parent turn.
pub(super) struct Pending {
    reply: oneshot::Sender<Vec<UserInputAnswer>>,
    input: Input,
}

pub(super) enum Turn {
    Replacing(Box<(Live, Run)>),
    ReplacementStopped(String),
    Running,
    Awaiting(HashMap<String, Pending>),
    Stopping,
    InputRejected(i64),
    Settled(std::time::Instant),
}

pub(super) enum Event {
    Replace(Box<(Live, Run)>),
    Closed,
    Ask(oneshot::Sender<Vec<UserInputAnswer>>, Input),
    Answer(String, Vec<UserInputAnswer>),
    Stop,
    RejectInput(i64),
    Done,
    Begin,
}

pub(super) enum Effect {
    Launch(Box<(Live, Run)>),
    Interrupted(String),
    Rejected(i64),
    None,
    Request(String),
    Decline(oneshot::Sender<Vec<UserInputAnswer>>),
    Answer(
        oneshot::Sender<Vec<UserInputAnswer>>,
        Vec<UserInputAnswer>,
        Value,
    ),
    Interrupt,
}

pub(super) fn step(state: &mut Turn, event: Event) -> Result<Effect> {
    match event {
        Event::Replace(next) if matches!(state, Turn::Settled(_)) => {
            *state = Turn::Replacing(next);
            Ok(Effect::Interrupt)
        }
        Event::Stop if let Turn::Replacing(next) = state => {
            *state = Turn::ReplacementStopped(next.0.message.clone());
            Ok(Effect::None)
        }
        Event::Closed => Ok(match std::mem::replace(state, Turn::Stopping) {
            Turn::InputRejected(seq) => Effect::Rejected(seq),
            Turn::Replacing(next) => Effect::Launch(next),
            Turn::ReplacementStopped(message) => Effect::Interrupted(message),
            _ => Effect::None,
        }),
        Event::Ask(reply, input) if matches!(state, Turn::Running | Turn::Awaiting(_)) => {
            if matches!(state, Turn::Running) {
                *state = Turn::Awaiting(HashMap::new());
            }
            let Turn::Awaiting(pending) = state else {
                unreachable!()
            };
            // Codex caps concurrent server requests at 32. Bound other providers too.
            // The desktop has a single plan review slot per session. A second gate
            // must never replace a review the user is still deciding.
            if pending.len() >= MAX_PENDING_INPUTS
                || (matches!(input, Input::Plan)
                    && pending.values().any(|p| matches!(p.input, Input::Plan)))
            {
                return Ok(Effect::Decline(reply));
            }
            let request = uuid::Uuid::new_v4().to_string();
            pending.insert(request.clone(), Pending { reply, input });
            Ok(Effect::Request(request))
        }
        Event::Answer(id, answers) => {
            let Turn::Awaiting(pending) = state else {
                bail!("input request expired")
            };
            let Pending { reply, input } = pending.remove(&id).context("input request expired")?;
            if pending.is_empty() {
                *state = Turn::Running;
            }
            let resolved = input.resolve(&id, &answers);
            Ok(Effect::Answer(reply, answers, resolved))
        }
        Event::Stop if matches!(state, Turn::Running | Turn::Awaiting(_)) => {
            *state = Turn::Stopping;
            Ok(Effect::Interrupt)
        }
        Event::RejectInput(seq) if matches!(state, Turn::Running | Turn::Awaiting(_)) => {
            *state = Turn::InputRejected(seq);
            Ok(Effect::None)
        }
        Event::Begin if matches!(state, Turn::Settled(_)) => {
            *state = Turn::Running;
            Ok(Effect::None)
        }
        Event::Done => {
            *state = Turn::Settled(std::time::Instant::now());
            Ok(Effect::None)
        }
        _ => Ok(Effect::None),
    }
}
