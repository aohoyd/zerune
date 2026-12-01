//! Extra reads for the vertical project panel. Reuse the inbox archive and branch caches.
use std::collections::HashSet;

use opencode_kit::servers::ServerKey;
use rune::Tx;

use crate::{App, layout_state::TabLayout, settings::Organize};

pub(in crate::session::inbox) fn prepare(s: &mut App, server: &ServerKey, now: f64, tx: &mut Tx) -> (bool, bool) {
    if s.tab_layout() != TabLayout::Vertical || s.settings.sidebar_organize.effective() != Organize::ProjectPanel {
        return (false, false);
    }
    let archive_changed = super::super::model::load_archived(s, now, tx);
    let stamp = (server.clone(), rune::Tracked::version(&s.sessions));
    let branches = &s.sidebar_inbox.branches;
    let branches_ready = if branches.project_sessions.as_ref() == Some(&stamp) {
        !branches.landed.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    } else {
        let dirs: HashSet<_> = s.sessions.iter().filter(|info| info.parent.is_none()).map(|info| info.directory.clone()).collect();
        s.sidebar_inbox.branches.observe(server, dirs);
        s.sidebar_inbox.branches.project_sessions = Some(stamp);
        true
    };
    (archive_changed, branches_ready)
}
