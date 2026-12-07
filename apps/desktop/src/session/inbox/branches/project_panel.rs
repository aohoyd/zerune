//! Extra reads for the vertical project panel. Reuse the inbox archive and branch caches.
use std::collections::HashSet;

use opencode_kit::servers::ServerKey;
use rune::Tx;

use crate::App;

pub(in crate::session::inbox) fn prepare(s: &mut App, server: &ServerKey, now: f64, tx: &mut Tx) -> (bool, bool) {
    if s.nav_surface() != crate::tabs::actions::NavSurface::ProjectPanel {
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
    let local = cfg!(not(target_arch = "wasm32")) && matches!(&*s.source, crate::Source::Live {server, ..} if server.is_local());
    let visible = s.shows_sidebar() && (*s.sidebar_open || s.peek_state().shown());
    let mut observed = Vec::new();
    let mut changed = visible && local && s.sidebar_inbox.branches.requests.borrow_mut().poll(now, s.waker.as_ref(), tx, &mut observed);
    for (dir, branch) in observed {
        if s.sidebar_inbox.branches.get(server, &dir) != branch.as_deref() || !s.sidebar_inbox.branches.settled(server, &dir) {
            s.sidebar_inbox.branches.record_branch(server, &dir, branch);
            changed = true;
        }
    }
    if changed { rune::Tracked::touch(s.sidebar_inbox.state_tracked()); }
    (archive_changed || changed, branches_ready)
}
