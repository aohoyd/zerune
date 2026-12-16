//! Like packages/desktop/features/annotations/src/line_comments/cards.rs, a removal
//! releases the composer card. Resolution only closes the comment in viewers.
use super::{Comment, LocalOwner, Resolution, Snapshot};
use crate::line_comments::{LineCommentsHost, Spot, focus, machine};
use std::collections::BTreeMap;

pub enum Close {
    Resolve,
    Remove,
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
    let server = opencode_kit::servers::ServerKey::new(&owner.server);
    let bucket = super::super::resolve_bucket(host, &server);
    let lc = host.line_comments_mut();
    let Some(session) = lc.by_server.get_mut(&bucket).and_then(|m| m.get_mut(&owner.session)) else {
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
                session: owner.session.clone(),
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
