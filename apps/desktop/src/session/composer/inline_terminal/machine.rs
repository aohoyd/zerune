//! Each launch has its own reply channel. Dropping the receiver retires that generation,
//! so a late reply can only release its PTY, never attach to a reopened draft.

use std::sync::mpsc::Receiver;

use opencode_feature_terminal_surface::calls::inline::Attached;
use terminal::CaptureBatch;

pub(super) type Reply = Result<Box<Attached>, String>;

#[derive(Default)]
pub(super) enum State {
    #[default]
    Closed,
    Opening(Receiver<Reply>, Input),
    Attached(Box<Attached>, Input),
    Review(CaptureBatch, Option<String>),
}

// Never pass a suffix to the shell when the prefix arrived before attachment.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Input {
    Clear,
    RejectLine,
}

pub(super) enum Event {
    Open(Receiver<Reply>),
    Ready(Reply),
    EarlyInput,
    DiscardLine,
    Frozen(CaptureBatch, Option<String>),
    Return,
    Abandon,
}

pub(super) enum Effect {
    Launch,
    Redraw,
    Release(State),
    Restore(CaptureBatch, Option<String>),
}

pub(super) fn step(state: &mut State, event: Event) -> Effect {
    match event {
        Event::Open(rx) => {
            *state = State::Opening(rx, Input::Clear);
            Effect::Launch
        }
        Event::Ready(result) => {
            let State::Opening(_, input) = state else {
                return Effect::Redraw;
            };
            *state = match result {
                Ok(pty) => State::Attached(pty, *input),
                Err(message) => State::Review(CaptureBatch::default(), Some(message)),
            };
            Effect::Redraw
        }
        Event::EarlyInput | Event::DiscardLine => {
            if let State::Opening(_, input) | State::Attached(_, input) = state {
                *input = if matches!(event, Event::DiscardLine) {
                    Input::Clear
                } else {
                    Input::RejectLine
                };
            }
            Effect::Redraw
        }
        Event::Frozen(batch, error) => {
            Effect::Release(std::mem::replace(state, State::Review(batch, error)))
        }
        Event::Return => match std::mem::take(state) {
            State::Review(batch, error) => Effect::Restore(batch, error),
            other => Effect::Release(other),
        },
        Event::Abandon => Effect::Release(std::mem::take(state)),
    }
}
