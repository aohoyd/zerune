//! Carry a one-time journal receipt through zerune-harness, including in-place
//! steering. Strip it before Codex sees the prompt, expand native localImage
//! inputs and associate the RPC reply with exactly this user event.
use crate::{codex_history, store::Store};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use zerune_proto::RunRequest;

pub const DATABASE: &str = "RUNE_CODEX_IMAGE_DATABASE";
pub const SESSION: &str = "RUNE_CODEX_IMAGE_SESSION";
const RECEIPT: &str = "\n\nRune image input: ";

pub fn prepare(req: &mut RunRequest, database: &Path, session: &str) -> Option<String> {
    req.env
        .insert(DATABASE.into(), database.to_string_lossy().into_owned());
    req.env.insert(SESSION.into(), session.into());
    // Native commands bypass turn/start and must keep their exact arguments.
    if req.attachments.is_empty() && req.prompt.trim_start().starts_with(['/', '[']) {
        let decoded = zerune_proto::invocation::invocation_prompt(&req.prompt);
        if matches!(
            zerune_proto::invocation::leading_command(&decoded),
            Some(("compact" | "review", _))
        ) {
            return None;
        }
    }
    let token = uuid::Uuid::new_v4().to_string();
    req.prompt.push_str(RECEIPT);
    req.prompt.push_str(&token);
    Some(token)
}

pub struct Source {
    db: Store,
    session: String,
    history: codex_history::State,
    inputs: HashMap<String, State>,
}

pub struct Input {
    pub seq: i64,
    pub message: String,
    pub paths: Vec<String>,
}

enum State {
    Starting {
        id: u64,
        thread: String,
        seq: i64,
        kind: &'static str,
    },
    Steering {
        id: u64,
        thread: String,
        input: Input,
    },
    Retry(Input),
}

enum Event<'a> {
    Start(&'a str),
    Sent(String, State),
    Reply(u64, &'a Value),
}

enum Effect<'a> {
    Expand(Input),
    Record {
        seq: i64,
        thread: String,
        turn: &'a str,
        kind: &'static str,
    },
    None,
}

impl Source {
    pub fn from_env() -> Result<Option<Self>> {
        let Some(database) = std::env::var_os(DATABASE) else {
            return Ok(None);
        };
        let session = std::env::var_os(SESSION)
            .and_then(|v| v.into_string().ok())
            .context("missing Codex session")?;
        Ok(Some(Self {
            db: Store::adapter(Path::new(&database))?,
            session,
            history: codex_history::State::from_env()?,
            inputs: HashMap::new(),
        }))
    }

    pub fn waiting(&self) -> bool {
        self.history.waiting()
            || self
                .inputs
                .values()
                .any(|state| !matches!(state, State::Retry(_)))
    }

    fn step<'a>(&mut self, event: Event<'a>) -> Effect<'a> {
        match event {
            Event::Start(token) => {
                if matches!(self.inputs.get(token), Some(State::Retry(_)))
                    && let Some(State::Retry(input)) = self.inputs.remove(token)
                {
                    return Effect::Expand(input);
                }
            }
            Event::Sent(token, state) => {
                self.inputs.insert(token, state);
            }
            Event::Reply(id, frame) => {
                let Some((token, state)) = self.inputs.extract_if(|_, state| matches!(state,
                    State::Starting { id: pending, .. } | State::Steering { id: pending, .. }
                    if id == *pending
                )).next() else { return Effect::None };
                let (seq, thread, turn, kind) = match state {
                    State::Starting {
                        thread, seq, kind, ..
                    } => (seq, thread, &frame["result"]["turn"]["id"], kind),
                    State::Steering { thread, input, .. } => {
                        if frame.get("error").is_some() {
                            // Only this transport's rejected steer may replay its receipt.
                            self.inputs.insert(token, State::Retry(input));
                            return Effect::None;
                        }
                        (input.seq, thread, &frame["result"]["turnId"], "steer")
                    }
                    State::Retry(_) => unreachable!(),
                };
                if let Some(turn) = turn.as_str().filter(|v| !v.is_empty()) {
                    return Effect::Record {
                        seq,
                        thread,
                        turn,
                        kind,
                    };
                }
            }
        }
        Effect::None
    }

    pub fn replied(&mut self, frame: &mut Value) -> Result<Option<Value>> {
        if self.history.waiting() {
            return self.history.reply(frame, &self.db, &self.session);
        }
        if let Some(id) = frame["id"].as_u64()
            && let Effect::Record {
                seq,
                thread,
                turn,
                kind,
            } = self.step(Event::Reply(id, frame))
        {
            self.db
                .record_turn(&self.session, seq, &thread, turn, kind)?;
        }
        Ok(None)
    }

    pub fn expand(&mut self, frame: &mut Value) -> Result<bool> {
        if frame["method"] == "thread/start" {
            self.history.start(frame);
            return Ok(true);
        }
        if !matches!(frame["method"].as_str(), Some("turn/start" | "turn/steer")) {
            return Ok(false);
        }
        let steer = frame["method"] == "turn/steer";
        let id = frame["id"].as_u64().context("missing Codex request id")?;
        let thread = frame["params"]["threadId"]
            .as_str()
            .context("missing Codex thread")?
            .to_owned();
        let Some(input) = frame["params"]["input"].as_array_mut() else {
            return Ok(false);
        };
        let Some(text) = input.iter_mut().find(|i| i["type"] == "text") else {
            return Ok(false);
        };
        let Some((prompt, token)) = text["text"].as_str().and_then(|s| s.rsplit_once(RECEIPT))
        else {
            return Ok(false);
        };
        if uuid::Uuid::parse_str(token).is_err() {
            return Ok(false);
        }
        let receipt = match self.step(Event::Start(token)) {
            Effect::Expand(input) if !steer => input,
            _ => self
                .db
                .take_codex_input(&self.session, token)?
                .context("expired Codex input")?,
        };
        // The harness serializes RPCs. Bound retained attachments even if a
        // future transport stops redelivering rejected steers.
        anyhow::ensure!(self.inputs.len() < 32, "too many outstanding Codex inputs");
        let seed = !steer && self.history.seed();
        let prompt = if seed {
            self.db
                .fork_prompt(&self.session, Some(&receipt.message), prompt.to_owned())?
        } else {
            prompt.to_owned()
        };
        let token = token.to_owned();
        text["text"] = prompt.into();
        for path in &receipt.paths {
            if !input
                .iter()
                .any(|i| i["type"] == "localImage" && i["path"] == *path)
            {
                input.push(json!({"type":"localImage", "path":path}));
            }
        }
        let pending = if steer {
            State::Steering {
                id,
                thread,
                input: receipt,
            }
        } else {
            State::Starting {
                id,
                thread,
                seq: receipt.seq,
                kind: if seed { "seed" } else { "start" },
            }
        };
        self.step(Event::Sent(token, pending));
        Ok(true)
    }
}
