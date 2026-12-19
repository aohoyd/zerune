//! packages/core/src/session/message-updater.ts keeps the input from the call
//! and replaces progress with the self-contained terminal metadata.
use serde_json::Value;
use zerune_proto::ExecuteMetadata;

#[derive(Default)]
pub(super) enum State {
    #[default]
    Waiting,
    Active {
        progress_budget: usize,
    },
    Finished,
}

pub(super) enum Event<'a> {
    Running(Option<&'a Value>),
    Finish {
        failed: bool,
        metadata: Option<&'a Value>,
    },
}

pub(super) struct Effects {
    pub start: bool,
    pub update: Update,
}

pub(super) enum Update {
    None,
    Progress(Box<ExecuteMetadata>),
    Finish {
        failed: bool,
        metadata: Option<Box<ExecuteMetadata>>,
    },
}

pub(super) fn step(state: &mut State, event: Event<'_>) -> Effects {
    let start = match state {
        State::Waiting => true,
        State::Active { .. } => false,
        State::Finished => {
            return Effects {
                start: false,
                update: Update::None,
            };
        }
    };
    let update = match event {
        Event::Running(metadata) => {
            // Progress carries cumulative lists. Bound the total journal cost
            // independently of the final result, which always gets a fresh budget.
            let mut budget = match state {
                State::Active { progress_budget } => *progress_budget,
                _ => 1024 * 1024,
            };
            let data = metadata.and_then(|m| ExecuteMetadata::read_with_budget(m, &mut budget));
            *state = State::Active {
                progress_budget: budget,
            };
            data.map_or(Update::None, Update::Progress)
        }
        Event::Finish { failed, metadata } => {
            *state = State::Finished;
            Update::Finish {
                failed,
                metadata: metadata.and_then(ExecuteMetadata::read),
            }
        }
    };
    Effects { start, update }
}
