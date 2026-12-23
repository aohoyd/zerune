//! Windows check out the same transcript map from the server vault. Track applied journal
//! positions with that map's identity so two windows receiving a delta append it only once.
use super::{STATE, command, timeline};
use crate::App;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static POSITIONS: RefCell<HashMap<(u64,String),i64>> = RefCell::new(HashMap::new());
}

pub(super) fn applied_after(s: &App, session: &str, through: i64) -> bool {
    let key = (rune::Tracked::id(&s.transcripts), session.to_owned());
    POSITIONS.with_borrow(|positions| positions.get(&key).is_some_and(|&seq| seq > through))
}

/// Keep startup rows in journal order for each session. Publish the entire
/// turn history in the frame that receives the last row from the snapshot.
/// A new bridge continues from the received cursor, including buffered rows.
#[derive(Default)]
pub(super) enum CatchUp {
    #[default]
    AwaitingSnapshot,
    Live,
    Reading(HashMap<String, PendingRows>),
}

pub(super) struct PendingRows {
    through: i64,
    rows: Vec<Value>,
}

pub(super) enum JournalEvent<'a> {
    Connected(&'a serde_json::Map<String, Value>),
    Row(Value),
}

impl CatchUp {
    pub(super) fn reading(&self, session: &str) -> bool {
        matches!(self, Self::Reading(pending) if pending.contains_key(session))
    }

    pub(super) fn step(&mut self, event: JournalEvent<'_>) -> Vec<Value> {
        match event {
            JournalEvent::Connected(ends) => {
                if ends.is_empty() {
                    if matches!(self, Self::AwaitingSnapshot) { *self = Self::Live; }
                    return Vec::new();
                }
                let mut pending = match std::mem::take(self) {
                    Self::Reading(pending) => pending,
                    Self::Live | Self::AwaitingSnapshot => HashMap::new(),
                };
                for (session, through) in ends
                    .iter()
                    .filter_map(|(id, end)| Some((id, end.as_i64()?)))
                {
                    pending
                        .entry(session.clone())
                        .and_modify(|batch| batch.through = through)
                        .or_insert_with(|| PendingRows {
                            through,
                            rows: Vec::new(),
                        });
                }
                *self = Self::Reading(pending);
                Vec::new()
            }
            JournalEvent::Row(row) => {
                let Self::Reading(pending) = self else {
                    return vec![row];
                };
                let session = row["session"].as_str().unwrap_or_default();
                let Some(batch) = pending.get_mut(session) else {
                    return vec![row];
                };
                if row["seq"].as_i64().is_some_and(|seq| seq >= batch.through) {
                    let mut rows = pending.remove(session).unwrap().rows;
                    rows.push(row);
                    if pending.is_empty() {
                        *self = Self::Live;
                    }
                    rows
                } else {
                    batch.rows.push(row);
                    Vec::new()
                }
            }
        }
    }
}

pub(super) struct Replay {
    through: i64,
    history: Vec<Value>,
    live: Vec<Value>,
}

pub fn open(s: &mut App, session: &str) {
    if s.kernel.slots.get(&STATE).catch_up.reading(session)
        || s.transcripts.contains_key(session)
        || s.kernel.slots.get(&STATE).replays.contains_key(session)
    {
        return;
    }
    let through = s.kernel.slots.get(&STATE).cursor;
    if through == 0 {
        return;
    }
    s.kernel.slots.get_mut(&STATE).replays.insert(
        session.into(),
        Replay {
            through,
            history: Vec::new(),
            live: Vec::new(),
        },
    );
    page(s, session, 0);
}

fn page(s: &mut App, session: &str, after: i64) {
    if let Err(error) = command(
        s,
        json!({"op":"read","id":{"history":session},"session":session,"after":after}),
    ) {
        s.kernel.slots.get_mut(&STATE).replays.remove(session);
        crate::status_toast::fail(s, "Could not read chat history", error);
    }
}

pub(super) fn received(s: &mut App, session: &str, reply: &Value) {
    let Some(replay) = s.kernel.slots.get_mut(&STATE).replays.get_mut(session) else {
        return;
    };
    let through = replay.through;
    if let Some(rows) = reply["result"].as_array() {
        replay.history.extend(
            rows.iter()
                .take_while(|row| row["seq"].as_i64().is_some_and(|seq| seq <= through))
                .cloned(),
        );
        if rows.len() == 512
            && let Some(last) = rows.last().and_then(|v| v["seq"].as_i64())
            && last < through
        {
            page(s, session, last);
            return;
        }
    } else {
        s.kernel.slots.get_mut(&STATE).replays.remove(session);
        crate::status_toast::fail(
            s,
            "Could not read chat history",
            reply["error"].as_str().unwrap_or("Invalid journal page"),
        );
        return;
    }
    if let Some(replay) = s.kernel.slots.get_mut(&STATE).replays.remove(session) {
        // Another window may have populated the shared transcript while these
        // pages were in flight. Only an empty cache needs its position reset.
        if !s.transcripts.contains_key(session) {
            POSITIONS.with_borrow_mut(|positions| {
                positions.remove(&(rune::Tracked::id(&s.transcripts), session.into()));
            });
        }
        for row in replay.history {
            apply(s, session, &row);
        }
        for event in replay.live {
            apply_live(s, session, &event);
        }
    }
}

/// The bridge that owned the page requests has gone away. The journal
/// includes any live rows buffered by the old replay, up to the new cursor.
pub(super) fn resume(s: &mut App) {
    // A failed send drops its replay. Let packages/desktop/apps/desktop/src/session/pages/shown.rs
    // try again once on the new link, keeping the mark between connection attempts.
    if let crate::Route::Session { server, id } = rune::Tracked::untracked(&s.route)
        && server == crate::servers::runtime::active(s)
        && rune::Tracked::untracked(&s.launch).shown_read.as_ref() == Some(id)
        && super::owns(s, id)
    {
        let parent = super::subagents::journal(id);
        let journal = parent.as_deref().unwrap_or(id);
        let transcripts = rune::Tracked::untracked(&s.transcripts);
        if !transcripts.contains_key(id)
            && !transcripts.contains_key(journal)
            && !s.kernel.slots.untracked(&STATE).replays.contains_key(journal)
        {
            s.launch.shown_read = None;
        }
    }
    let sessions = std::mem::take(&mut s.kernel.slots.get_mut(&STATE).replays);
    for session in sessions.into_keys() {
        open(s, &session);
    }
}

pub(super) fn live(s: &mut App, session: &str, row: &Value) {
    if !s.transcripts.contains_key(session)
        && POSITIONS.with_borrow(|positions| {
            positions.contains_key(&(rune::Tracked::id(&s.transcripts), session.into()))
        })
    {
        open(s, session);
    }
    if let Some(replay) = s.kernel.slots.get_mut(&STATE).replays.get_mut(session) {
        replay.live.push(row.clone());
    } else {
        apply_live(s, session, row);
    }
}

fn apply_live(s: &mut App, session: &str, row: &Value) {
    let event = &row["event"];
    if event["type"] == "rewind" {
        let boundary = event["boundary"].as_str();
        let kind = if event["committed"].is_string() {
            "session.revert.committed"
        } else if boundary.is_some() { "session.revert.staged" } else { "session.revert.cleared" };
        s.apply_event(kind, &json!({"sessionID":session,"revert":{"messageID":boundary},"to":event["committed"]}));
        return;
    }
    apply(s, session, row);
    super::capabilities::confirm_live_access(s, session, &row["event"]);
}

fn apply(s: &mut App, session: &str, row: &Value) {
    let event = &row["event"];
    if matches!(
        event["type"].as_str(),
        Some("rewind" | "created" | "archiveChanged" | "deleted" | "titleChanged")
    ) {
        return;
    }
    let Some(seq) = row["seq"].as_i64() else {
        return;
    };
    super::native_sessions::observe(s, session, event);
    // Options belong to this window even when a sibling already updated the shared transcript.
    if event["type"] == "user" {
        s.kernel.slots.get_mut(&STATE).options.insert(session.into(), event["options"].clone());
    }
    let key = (rune::Tracked::id(&s.transcripts), session.to_owned());
    let applied = POSITIONS.with_borrow_mut(|positions| {
        let cursor = positions.entry(key).or_default();
        if seq <= *cursor {
            return false;
        }
        *cursor = seq;
        true
    });
    if applied {
        timeline::apply(
            s,
            session,
            row["message"].as_str().unwrap_or_default(),
            event,
            row["at"].as_i64().filter(|at| *at > 0).unwrap_or(*s.now_ms),
        );
    }
}
