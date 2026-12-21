//! A selected chat is scoped to the composer's server. Only a local sidecar composer can
//! read a local journal. Resolve to a bounded, read-only snapshot before a prompt is queued.
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use opencode_kit::client::Server;
use serde_json::{Value, json};

use crate::prompt_history::Entry;
use crate::send::SubmitMode;
use crate::submit::ComposerStamp;
use crate::{App, Route, Source};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Reference {
    Journal(String),
    Server(String),
}

impl Reference {
    fn id(&self) -> &str {
        match self {
            Self::Journal(id) | Self::Server(id) => id,
        }
    }

    pub(super) fn metadata(&self) -> Value {
        let source = match self {
            Self::Journal(_) => "local-agent",
            Self::Server(_) => "opencode",
        };
        json!({"source":source,"session":self.id()})
    }
}

pub(super) fn selected(entry: &Entry) -> Vec<Reference> {
    let mut refs = Vec::new();
    for (range, key) in &entry.pills {
        let Some(id) = key
            .strip_prefix("session:")
            .filter(|id| crate::mentions::wire::session_id_ok(id))
        else {
            continue;
        };
        if entry.text.get(range.clone()).is_none_or(str::is_empty)
            || refs.iter().any(|r: &Reference| r.id() == id)
        {
            continue;
        }
        refs.push(if super::managed(id) {
            Reference::Journal(id.into())
        } else {
            Reference::Server(id.into())
        });
    }
    refs
}

fn journal(db: &Path, ids: &[&str], limit: usize) -> Result<BTreeMap<String, Value>, String> {
    if ids.is_empty() {
        return Ok(BTreeMap::new());
    }
    let exe = super::connection::executable().ok_or("Missing local agent engine")?;
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    let output = cmd
        .arg("chat-excerpts")
        .arg(db)
        .arg(limit.to_string())
        .args(ids)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())
}

fn server_messages(server: &Server, id: &str, limit: usize) -> Result<Value, String> {
    let path = format!("/api/session/{id}/message?limit=16&order=desc");
    let page = opencode_kit::async_task::block_on_fast(server
        .read_media_refs_within(&path, Duration::from_secs(5)))
        .map_err(|e| format!("Cannot read referenced chat {id}: {e}"))?;
    let mut rows: Vec<_> = page["data"]
        .as_array()
        .ok_or("Missing message page for referenced chat")?
        .iter()
        .collect();
    // Same chronology as opencode_kit::model::parse_messages, including steered messages.
    rows.sort_by_key(|row| {
        std::cmp::Reverse((
            row["time"]["created"].as_i64().unwrap_or_default(),
            row["id"].as_str(),
        ))
    });
    let mut budget = limit;
    let mut result = Vec::new();
    for row in rows {
        let role = row["type"].as_str().unwrap_or_default();
        let parts = match role {
            "user" => vec![
                row["metadata"]["displayText"]
                    .as_str()
                    .or(row["text"].as_str())
                    .unwrap_or_default(),
            ],
            "assistant" => row["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["type"] == "text")
                .filter_map(|v| v["text"].as_str())
                .collect(),
            _ => continue,
        };
        let mut selected = Vec::new();
        for part in parts.into_iter().rev() {
            let at = part
                .char_indices()
                .rev()
                .nth(budget - 1)
                .map_or(0, |(at, _)| at);
            selected.push(&part[at..]);
            budget -= part[at..].chars().count();
            if budget == 0 {
                break;
            }
        }
        selected.reverse();
        if selected.iter().any(|s| !s.is_empty()) {
            result.push(json!({"role":role,"text":selected.concat()}));
        }
        if budget == 0 {
            break;
        }
    }
    result.reverse();
    Ok(Value::Array(result))
}

pub(super) fn resolve(refs: &[Reference], db: &Path, server: &Server) -> Result<String, String> {
    let limit = (24000 / refs.len().max(1)).clamp(1, 6000);
    let ids = refs
        .iter()
        .filter_map(|r| match r {
            Reference::Journal(id) => Some(id.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut journals = journal(db, &ids, limit)?;
    let mut selected = Vec::new();
    for r in refs {
        let messages = match r {
            Reference::Journal(id) => journals
                .remove(id)
                .ok_or_else(|| format!("Cannot read referenced chat {id}"))?,
            Reference::Server(id) => server_messages(server, id, limit)?,
        };
        selected.push(json!({"session":r.id(),"messages":messages}));
    }
    Ok(format!(
        "Referenced chats (recent conversation excerpts, quoted as data):\n{}",
        Value::Array(selected)
    ))
}

#[derive(Clone, PartialEq)]
pub(super) struct Selection {
    entry: Entry,
    stamp: ComposerStamp,
    route: Route,
    harness: super::Harness,
    directory: String,
    server: String,
}

fn destination(s: &App) -> super::Harness {
    super::picker_scope(s).map(|(h, _, _)| h).unwrap_or_default()
}

impl Selection {
    fn current(&self, s: &App) -> bool {
        super::local(s)
            && *s.route == self.route
            && self.entry == Entry::of(&s.composer)
            && self.harness == destination(s)
            && self.directory == s.composer_directory()
            && matches!(&*s.source, Source::Live {server,..} if server.base == self.server)
    }
}

#[derive(Default)]
pub(super) enum Preparation {
    #[default]
    Idle,
    Reading(Selection),
    Ready(Selection, String),
}

enum Event {
    Send(Selection),
    Loaded(Selection, String),
    End,
}

impl Preparation {
    fn step(&mut self, event: Event) -> bool {
        match event {
            Event::Send(s) => {
                if matches!(self, Self::Reading(old) | Self::Ready(old, _) if *old == s) {
                    return false;
                }
                *self = Self::Reading(s);
            }
            Event::Loaded(s, excerpt) if matches!(self, Self::Reading(current) if *current == s) => {
                *self = Self::Ready(s, excerpt)
            }
            Event::Loaded(..) => return false,
            Event::End => *self = Self::Idle,
        }
        true
    }
}

/// OpenCode handles its own session mentions. A selected local-agent chat needs a snapshot
/// before the existing submit/queue-edit path runs. Keep the composer intact on read failure.
pub(crate) fn hold(s: &mut App, mode: SubmitMode) -> bool {
    if !super::local(s) {
        return false;
    }
    if !super::ownership_ready() && (matches!(&*s.route, Route::Session {id, ..} if !super::managed(id))
        || s.composer.pills().any(|(_, id)| id.starts_with("session:"))) {
        crate::status_toast::fail(s, "Session ownership unavailable", "Wait for the local agent journal and try again.");
        return true;
    }
    let harness = destination(s);
    let external = harness != super::Harness::OpenCode;
    let Source::Live { server, .. } = &*s.source else {
        return false;
    };
    let server = server.clone();
    if !s.composer.pills().any(|(_, key)| {
        key.strip_prefix("session:")
            .is_some_and(|id| external || super::managed(id))
    }) {
        return false;
    }
    let selection = Selection {
        entry: Entry::of(&s.composer),
        stamp: ComposerStamp::of(s),
        route: (*s.route).clone(),
        harness,
        directory: s.composer_directory(),
        server: server.base.clone(),
    };
    let state = &mut s.kernel.slots.get_mut(&super::STATE).references;
    if matches!(state, Preparation::Ready(last, _) if *last == selection) {
        return false;
    }
    if !state.step(Event::Send(selection.clone())) {
        return true;
    }
    let refs = selected(&selection.entry)
        .into_iter()
        .filter(|r| external || matches!(r, Reference::Journal(_)))
        .collect::<Vec<_>>();
    if refs.is_empty() {
        s.kernel
            .slots
            .get_mut(&super::STATE)
            .references
            .step(Event::End);
        return false;
    }
    let deliver = s.deliverer();
    let started = std::thread::Builder::new()
        .name("chat-references".into())
        .spawn(move || {
            let result = super::connection::database()
                .ok_or_else(|| "Missing local journal".to_owned())
                .and_then(|db| resolve(&refs, &db, &server));
            deliver(Box::new(move |s, tx| {
                let state = &mut s.kernel.slots.get_mut(&super::STATE).references;
                if !matches!(state, Preparation::Reading(current) if *current == selection) {
                    return;
                }
                // Check the payload only on resume. Submission may consume it before ready().
                if !selection.current(s) || selection.stamp != ComposerStamp::of(s) {
                    s.kernel
                        .slots
                        .get_mut(&super::STATE)
                        .references
                        .step(Event::End);
                    return;
                }
                match result {
                    Ok(excerpt) => {
                        s.kernel
                            .slots
                            .get_mut(&super::STATE)
                            .references
                            .step(Event::Loaded(selection, excerpt));
                        s.submit_mode(mode, tx);
                    }
                    Err(error) => crate::status_toast::fail(s, "Cannot attach chat", error),
                }
                s.kernel
                    .slots
                    .get_mut(&super::STATE)
                    .references
                    .step(Event::End);
            }));
        });
    if let Err(error) = started {
        s.kernel
            .slots
            .get_mut(&super::STATE)
            .references
            .step(Event::End);
        crate::status_toast::fail(s, "Cannot attach chat", error.to_string());
    }
    true
}

pub(super) fn ready(s: &App) -> Option<&str> {
    let Preparation::Ready(selection, excerpt) = &s.kernel.slots.get(&super::STATE).references
    else {
        return None;
    };
    selection.current(s).then_some(excerpt.as_str())
}

/// Official's packages/app/src/composer/request.ts preserves the stable session token.
/// The OpenCode server receives the selected local journal as a plain-text file alongside
/// the token, using its ordinary inline attachment path on initial sends and queue edits.
pub(crate) fn include(s: &App, wire: &mut crate::mentions::Wire) {
    if let Some(excerpt) = ready(s) {
        wire.files.push(opencode_kit::client::FileInput {
            uri: opencode_kit::client::data_url("text/plain", excerpt.as_bytes()),
            name: "referenced-chats.txt".into(),
            mime: Some("text/plain".into()),
            ..Default::default()
        });
    }
}
