//! zerune-harness opens a fresh thread for an unresumable run. Substitute a
//! native fork or resume + revert before it sees the thread and sends input.
//! Keep the harness's configuration, MCP ownership and request ID intact.
use crate::store::Store;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const ENV: &str = "RUNE_CODEX_HISTORY";

#[derive(Serialize, Deserialize)]
pub enum Open {
    Fork { thread: String, last: String },
    Revert { thread: String, before: String },
    Replay,
}

pub enum State {
    Ready,
    Opening(Open),
    Forking {
        start: Value,
        source: String,
        last: String,
    },
    Checking {
        start: Value,
        source: String,
        fork: Value,
        last: String,
    },
    Resuming {
        start: Value,
        thread: String,
        before: String,
    },
    Reverting {
        start: Value,
        resume: Value,
    },
    Replay,
}

enum Event {
    Start(Value),
    Reply(Value),
    Input,
}

enum Effect {
    Forward(Value),
    Request(Value),
    Bind { source: String, fork: Value },
    Seed,
    None,
}

impl State {
    pub fn from_env() -> Result<Self> {
        let Some(raw) = std::env::var_os(ENV) else {
            return Ok(Self::Ready);
        };
        let open: Option<Open> =
            serde_json::from_str(raw.to_str().context("invalid Codex history")?)?;
        Ok(open.map_or(Self::Ready, Self::Opening))
    }

    fn step(&mut self, event: Event) -> Effect {
        let state = std::mem::replace(self, Self::Ready);
        match (state, event) {
            (Self::Opening(open), Event::Start(start)) => {
                let mut request = start.clone();
                request["params"]["excludeTurns"] = true.into();
                match open {
                    Open::Fork { thread, last } => {
                        request["method"] = "thread/fork".into();
                        request["params"]["threadId"] = json!(thread);
                        request["params"]["lastTurnId"] = json!(last);
                        *self = Self::Forking {
                            start,
                            source: thread,
                            last,
                        };
                    }
                    Open::Revert { thread, before } => {
                        request["method"] = "thread/resume".into();
                        request["params"]["threadId"] = json!(thread);
                        *self = Self::Resuming {
                            start,
                            thread,
                            before,
                        };
                    }
                    Open::Replay => {
                        *self = Self::Replay;
                        return Effect::Request(start);
                    }
                }
                Effect::Request(request)
            }
            (
                Self::Forking {
                    start,
                    source,
                    last,
                },
                Event::Reply(fork),
            ) if fork["result"]["thread"]["forkedFromId"] == source
                && fork["result"]["thread"]["id"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty() && id != source) =>
            {
                // Older servers can silently ignore lastTurnId. Never deliver
                // a prompt until the fork's actual tail matches the snapshot.
                let request = json!({"id":start["id"],"method":"thread/turns/list",
                    "params":{"threadId":fork["result"]["thread"]["id"],"limit":1,
                              "sortDirection":"desc","itemsView":"notLoaded"}});
                *self = Self::Checking {
                    start,
                    source,
                    fork,
                    last,
                };
                Effect::Request(request)
            }
            (
                Self::Checking {
                    source, fork, last, ..
                },
                Event::Reply(page),
            ) if page["result"]["data"][0]["id"] == last => Effect::Bind { source, fork },
            (
                Self::Resuming {
                    start,
                    thread,
                    before,
                },
                Event::Reply(resume),
            ) if resume["result"]["thread"]["id"] == thread
                && resume["result"]["thread"]["historyMode"] == "paginated" =>
            {
                let request = json!({"id":start["id"],"method":"thread/revert",
                    "params":{"threadId":thread,"beforeTurnId":before}});
                *self = Self::Reverting { start, resume };
                Effect::Request(request)
            }
            (Self::Reverting { mut resume, .. }, Event::Reply(mut reverted))
                if reverted["result"]["thread"]["id"] == resume["result"]["thread"]["id"] =>
            {
                resume["result"]["thread"] = reverted["result"]["thread"].take();
                Effect::Forward(resume)
            }
            (
                Self::Resuming { start, .. }
                | Self::Reverting { start, .. }
                | Self::Forking { start, .. }
                | Self::Checking { start, .. },
                Event::Reply(_),
            ) => {
                *self = Self::Replay;
                Effect::Request(start)
            }
            (Self::Replay, Event::Input) => Effect::Seed,
            (state, _) => {
                *self = state;
                Effect::None
            }
        }
    }

    pub fn start(&mut self, frame: &mut Value) {
        if matches!(self, Self::Opening(_))
            && frame["method"] == "thread/start"
            && let Effect::Request(request) = self.step(Event::Start(frame.take()))
        {
            *frame = request;
        }
    }

    pub fn waiting(&self) -> bool {
        matches!(
            self,
            Self::Resuming { .. }
                | Self::Reverting { .. }
                | Self::Forking { .. }
                | Self::Checking { .. }
        )
    }

    pub fn reply(&mut self, frame: &mut Value, db: &Store, session: &str) -> Result<Option<Value>> {
        let (Self::Resuming { start, .. }
        | Self::Reverting { start, .. }
        | Self::Forking { start, .. }
        | Self::Checking { start, .. }) = self
        else {
            return Ok(None);
        };
        if frame.get("method").is_some() || frame["id"] != start["id"] {
            return Ok(None);
        }
        match self.step(Event::Reply(frame.take())) {
            Effect::Request(request) => return Ok(Some(request)),
            Effect::Forward(reply) => *frame = reply,
            Effect::Bind { source, fork } => {
                db.bind_fork(
                    session,
                    &source,
                    fork["result"]["thread"]["id"]
                        .as_str()
                        .context("missing fork ID")?,
                )?;
                *frame = fork;
            }
            _ => unreachable!(),
        }
        Ok(None)
    }

    pub fn seed(&mut self) -> bool {
        matches!(self.step(Event::Input), Effect::Seed)
    }
}
