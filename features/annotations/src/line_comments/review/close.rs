//! Like packages/desktop/features/annotations/src/line_comments/cards.rs, a removal
//! releases the composer card. Resolution only closes the comment in viewers.
use super::{Comment, LocalOwner, Resolution, Snapshot};
use crate::line_comments::{LineCommentsHost, Spot, focus, machine};
use opencode_kit::servers::ServerKey;
use rune::Tx;
use std::collections::BTreeMap;

pub enum Close {
    Resolve,
    Remove,
}

// Drafts in packages/desktop/features/annotations/src/line_comments/cards.rs
// only have an open list. Retire the row but keep any pending prompt attachment.
pub fn resolve_draft(host: &mut dyn LineCommentsHost, server: &ServerKey, sid: &str, id: &str, tx: &mut Tx) {
    if host.active_session_id() != Some(sid) || !host.same_peer_key(server, &host.active_server()) {
        return;
    }
    let lc = host.line_comments();
    if lc.reviews.get(id).is_some() || !lc.session_matching(server, sid, |a, b| host.same_peer_key(a, b))
        .is_some_and(|s| s.list().iter().any(|c| c.id == id))
    {
        return;
    }
    super::super::cards::close_draft(host, server, sid, id, Close::Resolve);
    clear_views(host, server, sid, id);
    tx.instant();
}

pub fn close(host: &mut dyn LineCommentsHost, id: &str, action: Close) {
    let store = &mut host.line_comments_mut().reviews;
    let Some(c) = store.get(id) else { return };
    let owner = match &c.snapshot {
        Snapshot::Local { local } => Some(local.clone()),
        Snapshot::Hosted { .. } => None,
    };
    match action {
        Close::Resolve => store.resolve(id),
        Close::Remove => store.remove(id),
    };
    if let Some(owner) = owner {
        closed(host, &owner, id, action);
    }
}

pub(in crate::line_comments) fn adopt(
    host: &mut dyn LineCommentsHost,
    rows: BTreeMap<String, Comment>,
) -> bool {
    let Some(previous) = host.line_comments_mut().reviews.adopt(rows) else {
        return false;
    };
    for (id, comment) in previous {
        let Snapshot::Local { local } = comment.snapshot else {
            continue;
        };
        let action = match host.line_comments().reviews.get(&id) {
            None => Close::Remove,
            Some(c)
                if c.resolution == Resolution::Resolved
                    && comment.resolution == Resolution::Open =>
            {
                Close::Resolve
            }
            _ => continue,
        };
        closed(host, &local, &id, action);
    }
    true
}

fn closed(host: &mut dyn LineCommentsHost, owner: &LocalOwner, id: &str, action: Close) {
    if matches!(action, Close::Remove) {
        host.detach_review_card(owner, id);
    }
    clear_views(host, &ServerKey::new(&owner.server), &owner.session, id);
}

fn clear_views(host: &mut dyn LineCommentsHost, server: &ServerKey, sid: &str, id: &str) {
    let bucket = super::super::resolve_bucket(host, server);
    let lc = host.line_comments_mut();
    let Some(session) = lc.by_server.get_mut(&bucket).and_then(|m| m.get_mut(sid)) else {
        return;
    };
    if let Some(target) = session
        .focus
        .target()
        .filter(|t| t.id == id)
        .or_else(|| session.focus.active().filter(|t| t.id == id))
        .cloned()
    {
        drop(focus::step(
            &mut lc.focus_seq,
            &mut session.focus,
            focus::Event::Removed(target),
        ));
    }
    let mut selections = Vec::new();
    for (&surface, modes) in &mut session.modes {
        modes.retain(|path, mode| {
            if !mode.opened(id) {
                return true;
            }
            let spot = Spot {
                server: server.clone(),
                session: sid.to_owned(),
                surface,
                path: path.clone(),
            };
            selections.push((spot, mode.selected()));
            machine::step(mode, machine::Event::Reset);
            false
        });
    }
    for (spot, range) in selections {
        if host.view_selection(&spot) == range {
            host.set_view_selection(&spot, None);
        }
    }
}
