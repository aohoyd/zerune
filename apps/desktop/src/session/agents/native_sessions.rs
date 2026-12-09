//! An editable OpenCode journal and its server session share one conversation.
//! Keep transport IDs for requests and resolve their relationship at display time.
use crate::App;
use opencode_kernel::Slot;
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Identities {
    journals: HashMap<String, String>,
    native: HashMap<String, String>,
    calls: HashMap<(String, String), String>,
    reviewers: HashMap<String, String>,
    first_projection: HashMap<String, String>,
}

static IDS: Slot<Identities> = Slot::new();

pub(super) fn observe(s: &mut App, journal: &str, event: &serde_json::Value) {
    match event["type"].as_str() {
        Some("sessionStarted") if event["harness"] == "opencode" => {
            if let Some(native) = event["sessionId"].as_str() { started(s, journal, native); }
        }
        Some("toolCall") if ids(s).and_then(|ids| ids.native(journal)).is_some() => {
            if let (Some(call), Some(projected)) = (event["id"].as_str(), event["projectedSession"].as_str()) {
                s.kernel.slots.get_or_default(&IDS).calls.insert((journal.into(), call.into()), projected.into());
            }
        }
        Some("toolResult") => {
            let Some(native) = event["output"].as_str()
                .and_then(|text| text.strip_prefix("The subagent is working in the background (sessionID: "))
                .and_then(|rest| rest.split_once(')')).map(|(id, _)| id)
                .filter(|id| id.starts_with("ses_")) else { return };
            let Some(call) = event["id"].as_str() else { return };
            if let Some(projection) = ids(s).and_then(|ids| ids.calls.get(&(journal.into(), call.into()))).cloned() {
                reviewer(s, &projection, native);
            }
        }
        _ => {}
    }
}

fn started(s: &mut App, journal: &str, native: &str) {
    if journal == native || !native.starts_with("ses_") { return; }
    let ids = s.kernel.slots.get_or_default(&IDS);
    ids.journals.insert(native.into(), journal.into());
    ids.native.insert(journal.into(), native.into());
    if s.active_session_id() == Some(journal) { s.list_children(native); }
}

fn reviewer(s: &mut App, projection: &str, native: &str) {
    let ids = s.kernel.slots.get_or_default(&IDS);
    ids.reviewers.insert(projection.into(), native.into());
    ids.first_projection.entry(native.into()).or_insert_with(|| projection.into());
}

pub(crate) fn open_target(s: &App, id: &str) -> Option<String> {
    let identities = ids(s)?;
    let target = identities.journal(id).or_else(|| identities.reviewer(id))?;
    s.session(target).map(|row| row.id.to_string())
}

pub(crate) fn ids(s: &App) -> Option<&Identities> {
    (super::local(s) || matches!(*s.source, crate::Source::Fixture)).then(|| s.kernel.slots.try_get(&IDS)).flatten()
}

impl Identities {
    pub(crate) fn journal(&self, native: &str) -> Option<&str> { self.journals.get(native).map(String::as_str) }
    pub(crate) fn native(&self, journal: &str) -> Option<&str> { self.native.get(journal).map(String::as_str) }
    pub(crate) fn reviewer(&self, projection: &str) -> Option<&str> { self.reviewers.get(projection).map(String::as_str) }
    pub(crate) fn shadow(&self, s: &App, projection: &str) -> bool {
        self.reviewer(projection).is_some_and(|id| s.session(id).is_some() || self.first_projection.get(id).is_some_and(|first| first != projection))
    }
}
