//! Windows check out the same transcript map from the server vault. Track applied journal
//! positions with that map's identity so two windows receiving a delta append it only once.
use super::{STATE, command, timeline};
use crate::App;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    static POSITIONS: RefCell<HashMap<(u32,String),i64>> = RefCell::new(HashMap::new());
}

pub(super) struct Replay {
    through: i64,
    live: Vec<Value>,
}

pub fn open(s: &mut App, session: &str) {
    if s.transcripts.contains_key(session)
        || s.kernel.slots.get(&STATE).replays.contains_key(session)
    {
        return;
    }
    let through = s.kernel.slots.get(&STATE).cursor;
    if through == 0 {
        return;
    }
    POSITIONS.with_borrow_mut(|positions| {
        positions.remove(&(rune::Tracked::id(&s.transcripts), session.into()));
    });
    s.kernel.slots.get_mut(&STATE).replays.insert(
        session.into(),
        Replay {
            through,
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
    let Some(through) = s
        .kernel
        .slots
        .get(&STATE)
        .replays
        .get(session)
        .map(|r| r.through)
    else {
        return;
    };
    let rows = reply["result"].as_array();
    if let Some(rows) = rows {
        for row in rows
            .iter()
            .take_while(|row| row["seq"].as_i64().is_some_and(|seq| seq <= through))
        {
            apply(s, session, row);
        }
        if rows.len() == 512
            && let Some(last) = rows.last().and_then(|v| v["seq"].as_i64())
            && last < through
        {
            page(s, session, last);
            return;
        }
    } else if let Some(error) = reply["error"].as_str() {
        crate::status_toast::fail(s, "Could not read chat history", error);
    }
    if let Some(replay) = s.kernel.slots.get_mut(&STATE).replays.remove(session) {
        for event in replay.live {
            apply_live(s, session, &event);
        }
    }
}

pub(super) fn live(s: &mut App, session: &str, row: &Value) {
    if let Some(replay) = s.kernel.slots.get_mut(&STATE).replays.get_mut(session) {
        replay.live.push(row.clone());
    } else {
        apply_live(s, session, row);
    }
}

fn apply_live(s: &mut App, session: &str, row: &Value) {
    apply(s, session, row);
    if row["event"]["type"] == "user"
        && let Some(h) = s.session(session).map(|i| i.agent.clone())
        && let Some(mode) = row["event"]["options"]["access"].as_str().and_then(opencode_kit::access::Access::parse)
    {
        crate::pickers::access::confirmed(s, &h, session, Some(mode));
    }
}

fn apply(s: &mut App, session: &str, row: &Value) {
    let event = &row["event"];
    if matches!(event["type"].as_str(),Some("created" | "archiveChanged" | "deleted")) {
        return;
    }
    let Some(seq) = row["seq"].as_i64() else {
        return;
    };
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
