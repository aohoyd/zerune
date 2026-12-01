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
    history::open(app, session);
    true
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
    if !owns(app, session) {
        return None;
    }
    let request = match write {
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
