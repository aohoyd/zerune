//! zeron-harness' Codex prompt_input emits text and skills. Carry a receipt for this
//! turn through its persistent steering path, then expand it to native app-server
//! localImage input at the wire boundary. Paths only come from the session journal.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use zeron_proto::RunRequest;

pub const DATABASE: &str = "RUNE_CODEX_IMAGE_DATABASE";
pub const SESSION: &str = "RUNE_CODEX_IMAGE_SESSION";
const RECEIPT: &str = "\n\nRune image input: ";

pub fn prepare(req: &mut RunRequest, database: &Path, session: &str) -> Option<String> {
    req.env
        .insert(DATABASE.into(), database.to_string_lossy().into_owned());
    req.env.insert(SESSION.into(), session.into());
    if req.attachments.is_empty() {
        return None;
    }
    let token = uuid::Uuid::new_v4().to_string();
    req.prompt.push_str(RECEIPT);
    req.prompt.push_str(&token);
    Some(token)
}

pub struct Source {
    database: PathBuf,
    session: String,
    steers: HashMap<String, Steer>,
}

enum Steer {
    Awaiting { id: u64, paths: Vec<String> },
    Rejected(Vec<String>),
}

enum Event<'a> {
    Sent { token: &'a str, id: u64, paths: &'a [String] },
    Replied { id: u64, rejected: bool },
    Start(&'a str),
}

impl Source {
    /// Called once when the provider transport starts. Claude uses the same adapter without
    /// either field; both are present together for every Codex run.
    pub fn from_env() -> Result<Option<Self>> {
        let Some(database) = std::env::var_os(DATABASE) else {
            return Ok(None);
        };
        let session = std::env::var_os(SESSION)
            .and_then(|s| s.into_string().ok())
            .context("missing Codex attachment session")?;
        Ok(Some(Self {
            database: database.into(),
            session,
            steers: HashMap::new(),
        }))
    }

    pub fn awaiting_steer(&self) -> bool {
        self.steers.values().any(|s| matches!(s, Steer::Awaiting { .. }))
    }

    pub fn replied(&mut self, frame: &Value) {
        if frame.get("method").is_none() && let Some(id) = frame["id"].as_u64() {
            self.step(Event::Replied { id, rejected: frame.get("error").is_some() });
        }
    }

    // zeron-harness redelivers a rejected steer as a fresh turn/start. Only that retry
    // can reuse its expanded paths, and only inside the same transport.
    fn step(&mut self, event: Event<'_>) -> Option<Vec<String>> {
        match event {
            Event::Sent { token, id, paths } => {
                self.steers.insert(token.to_owned(), Steer::Awaiting { id, paths: paths.to_vec() });
            }
            Event::Replied { id, rejected } => {
                self.steers.retain(|_, state| {
                    let Steer::Awaiting { id: pending, paths } = state else { return true };
                    if id != *pending { return true; }
                    if rejected { *state = Steer::Rejected(std::mem::take(paths)); }
                    rejected
                });
            }
            Event::Start(token) => {
                if matches!(self.steers.get(token), Some(Steer::Rejected(_)))
                    && let Some(Steer::Rejected(paths)) = self.steers.remove(token)
                {
                    return Some(paths);
                }
            }
        }
        None
    }
}

pub fn expand(frame: &mut Value, source: Option<&mut Source>) -> Result<bool> {
    let Some(source) = source else {
        return Ok(false);
    };
    if !matches!(frame["method"].as_str(), Some("turn/start" | "turn/steer")) {
        return Ok(false);
    }
    let steer = if frame["method"] == "turn/steer" { Some(frame["id"].as_u64().context("missing Codex steer request id")?) } else { None };
    let Some(input) = frame["params"]["input"].as_array_mut() else {
        return Ok(false);
    };
    let Some(text) = input.iter_mut().find(|i| i["type"] == "text") else {
        return Ok(false);
    };
    let Some((prompt, token)) = text["text"].as_str().and_then(|s| s.rsplit_once(RECEIPT)) else {
        return Ok(false);
    };
    if uuid::Uuid::parse_str(token).is_err() {
        return Ok(false);
    }
    let retry = if steer.is_none() { source.step(Event::Start(token)) } else { None };
    let paths = match retry {
        Some(paths) => paths,
        None => {
            let Some(paths) = crate::store::Store::take_image_inputs(&source.database, &source.session, token)? else {
                return Ok(false);
            };
            paths
        }
    };
    if let Some(id) = steer {
        source.step(Event::Sent { token, id, paths: &paths });
    }
    text["text"] = prompt.to_owned().into();
    for path in paths {
        if !input
            .iter()
            .any(|i| i["type"] == "localImage" && i["path"] == path)
        {
            input.push(json!({"type":"localImage", "path":path}));
        }
    }
    Ok(true)
}
