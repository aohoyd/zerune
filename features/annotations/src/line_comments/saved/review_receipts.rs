use super::{Phase, loaded};
use super::super::{LineComments, LineCommentsHost, review};

pub(super) struct Accepted {
    server: String,
    session: String,
    id: String,
    body: String,
}

fn mark_sent(store: &mut review::Store, server: &str, session: &str, id: &str, body: &str) {
    if store.get(id).is_some_and(|c| matches!(c.snapshot, review::Snapshot::Hosted { .. })
        && c.snapshot.belongs_to(server, session) && c.body.trim() == body.trim()) {
        store.step(id, review::Event::Send);
    }
}

pub fn accepted(comments: &mut LineComments, server: &str, session: &str, id: &str, body: &str) {
    if let Phase::Loading { receipts, .. } = &mut comments.saved.phase
        && comments.reviews.get(id).is_none()
    {
        receipts.push(Accepted { server: server.into(), session: session.into(), id: id.into(), body: body.into() });
        return;
    }
    mark_sent(&mut comments.reviews, server, session, id, body);
}

pub(super) fn replay(store: &mut review::Store, receipts: Vec<Accepted>) {
    for receipt in receipts {
        mark_sent(store, &receipt.server, &receipt.session, &receipt.id, &receipt.body);
    }
}

pub(super) fn sync(host: &mut dyn LineCommentsHost) -> bool {
    if !loaded(host.line_comments()) {
        return false;
    }
    let revision = host.line_comments().saved.review_revision;
    let changes = if host.line_comments().reviews.pending.is_empty() {
        Vec::new()
    } else {
        host.line_comments_mut().reviews.take_changes()
    };
    let Some(update) = host.sync_review_comments(revision, changes) else { return false };
    let (revision, changed) = match update {
        review::sync::Update::Current(revision) => (revision, false),
        review::sync::Update::Reload { revision, rows } => (revision, review::adopt(host, rows)),
    };
    host.line_comments_mut().saved.review_revision = Some(revision);
    changed
}
