//! Route session operations to the journal of the owning native agent.
use opencode_kit::client::Write;
use rune::{Tracked, Tx};
use serde_json::json;

use super::{command, history, owns};
use crate::App;
use crate::session::meta::open::{PageLoad, is_side_effects_armed};

/// A journal has no server page to wait for. Leave mode and focus with the
/// caller in packages/desktop/apps/desktop/src/session/meta/open.rs so only
/// the settled tab requests history during a held-key switch.
pub(crate) fn prepare_journal_open(app: &mut App, session: &str) -> bool {
    if !super::owns_or_fixture(app, session) {
        return false;
    }
    if Tracked::untracked(&app.opening).is_some() {
        *app.opening = None;
    }
    true
}

impl App {
    pub(crate) fn journal_page_load(&mut self, session: &str, page: PageLoad) -> PageLoad {
        if page != PageLoad::Deferred || !owns(self, session) {
            return page;
        }
        // Ownership can arrive after packages/desktop/apps/desktop/src/session/meta/open.rs
        // started holding the old transcript. No server page will finish that opening.
        if Tracked::untracked(&self.opening).as_ref().is_some_and(|o| o.id == session) {
            *self.opening = None;
        }
        PageLoad::Done
    }

    /// Like packages/desktop/apps/desktop/src/session/pages/shown.rs, read a restored
    /// route once. A journal never needs a server opening or a new focus commit.
    pub(crate) fn read_shown_journal(&mut self, session: &str) -> bool {
        if !super::owns_or_fixture(self, session) {
            return false;
        }
        if Tracked::untracked(&self.launch).shown_read.as_deref() != Some(session)
            && !Tracked::untracked(&self.queue.starts).has(session)
        {
            read_history(self, session);
        }
        true
    }
}

pub(crate) fn read_history(app: &mut App, session: &str) -> bool {
    if !owns(app, session) {
        return false;
    }
    let active = crate::servers::runtime::active(app);
    if is_side_effects_armed(app, active, session) {
        return true;
    }
    let parent = super::subagents::journal(session);
    let journal = parent.as_deref().unwrap_or(session);
    if !Tracked::untracked(&app.transcripts).contains_key(session) {
        // A startup snapshot can still be supplying this journal. Leave the
        // shown read unclaimed until history::open can actually start a replay.
        let state = app.kernel.slots.untracked(&super::STATE);
        if state.cursor == 0 || state.catch_up.reading(journal) {
            return true;
        }
        if matches!(Tracked::untracked(&app.route), crate::Route::Session { server, id } if server == active && id == session) {
            app.launch.shown_read = Some(session.to_owned());
        }
    } else if let Some(native) = super::native_sessions::ids(app).and_then(|ids| ids.native(session)) {
        // A cold replay lists children when native_sessions::started observes the mapping.
        app.list_children(native);
    }
    history::open(app, journal);
    true
}

/// Runs on the deep-link lookup worker, including when a remote server currently owns the window.
pub(crate) fn lookup_link(id: &str) -> Option<Vec<opencode_kit::model::SessionInfo>> {
    let path = super::connection::database()?;
    if !path.is_file() { return None; }
    let data = super::connection::query(&["lookup".as_ref(), path.as_os_str(), id.as_ref()], std::time::Duration::from_secs(5))?;
    for row in data.as_array()? {
        let session = row["id"].as_str()?;
        if let Some(parent) = row["projectionJournal"].as_str() {
            super::ownership::record_child(session, parent);
        } else {
            super::ownership::record(session);
        }
    }
    let rows = opencode_kit::model::parse_sessions(&data);
    rows.iter().any(|info| info.id == id).then_some(rows)
}

/// Returns the dispatch outcome for agent-owned sessions. Other writes use the server writer.
pub(crate) fn offer(app: &mut App, write: &Write) -> Option<bool> {
    let session = write.session()?;
    if super::local(app) && !super::ownership_ready() && !super::managed(session) {
        crate::status_toast::fail(app, "Session ownership unavailable", "The local agent journal could not be read.");
        return Some(false);
    }
    if !owns(app, session) {
        return None;
    }
    let request = match write {
        Write::Tracked { ticket, write } if matches!(write.as_ref(), Write::RevertStage { .. } | Write::RevertClear(_)) => {
            let boundary = match write.as_ref() {
                Write::RevertStage { message, .. } => Some(message),
                _ => None,
            };
            json!({"op":"rewind","session":session,"boundary":boundary,"id":{"rewind":session,"attempt":ticket.attempt}})
        }
        Write::Tracked { ticket, write } if matches!(write.as_ref(), Write::Fork { .. }) => {
            let Write::Fork { before, .. } = write.as_ref() else { unreachable!() };
            let title = opencode_feature_history::fork::fork_title(app.session(session).map_or("", |info| &info.title));
            json!({"op":"fork","session":session,"destination":opencode_kit::client::session_id(),
                "before":before,"title":title,"id":{"fork":ticket.attempt}})
        }
        Write::Rename { title, .. } => json!({"op":"rename","session":session,"title":title,"id":{"rename":session,"title":title}}),
        Write::Delete(_) => json!({"op":"delete","session":session,"id":{"delete":session}}),
        Write::Archive(_) | Write::Unarchive(_) => {
            let archived = matches!(write, Write::Archive(_));
            json!({"op":"setArchived","session":session,"archived":archived,
                "id":{"archive":session,"archived":archived}})
        }
        _ => {
            crate::status_toast::say(app, "Unavailable for this coding agent", "");
            return Some(false);
        }
    };
    Some(command(app, request).is_ok())
}

pub(super) fn fork_reply(app: &mut App, reply: &serde_json::Value, tx: &mut Tx) -> bool {
    let Some(attempt) = reply["id"]["fork"].as_u64() else { return false };
    let result = &reply["result"];
    let outcome = if let Some(id) = result["session"].as_str() {
        super::ownership::record(id);
        let mut info = app.session(id).cloned().unwrap_or_else(|| {
            super::sidebar::created(app, id, result, *app.now_ms)
        });
        if let Some(title) = result["title"].as_str() { info.title = title.into(); }
        Ok(Some(info))
    } else {
        use opencode_kit::wire_error::{WireError, WireKind};
        Err(WireError::new("fork", "", WireKind::Shape(reply["error"].as_str().unwrap_or("Missing fork result").into())))
    };
    opencode_feature_history::fork::settled(app, attempt as u32, outcome, tx);
    true
}
