//! Route session operations to the journal of the owning native agent.
use opencode_kit::client::Write;
use rune::Tx;
use serde_json::json;

use super::{command, history, owns};
use crate::App;
use crate::session::pages::PageOutcome;

pub(crate) fn open_session(app: &mut App, session: &str, tx: &mut Tx) -> bool {
    if !owns(app, session) {
        return false;
    }
    *app.opening = None;
    app.open_now(session, tx);
    true
}

pub(crate) fn read_history(app: &mut App, session: &str) -> bool {
    if !owns(app, session) {
        return false;
    }
    if let Some(native) = super::native_sessions::ids(app).and_then(|ids| ids.native(session)) {
        app.list_children(native);
    }
    history::open(app, super::subagents::journal(session).as_deref().unwrap_or(session));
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

/// OpenCode page reads already in flight can finish after a native chat opens.
pub(crate) fn owns_page(app: &App, result: &PageOutcome) -> bool {
    let session = match result {
        Ok(page) => &page.key.id,
        Err((key, ..)) => &key.id,
    };
    owns(app, session)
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
