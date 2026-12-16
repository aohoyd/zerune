use super::SavedSlot;
use super::super::{LineComments, LineCommentsHost, review};

#[derive(Default)]
pub(super) enum Read {
    #[default]
    Unread,
    Reading(SavedSlot),
}

pub(super) enum Phase {
    Loading {
        read: Read,
        /// Receipts can precede the corresponding annotation database rows on restart.
        receipts: Vec<Accepted>,
    },
    Read,
}

impl Default for Phase {
    fn default() -> Self {
        Self::Loading { read: Read::Unread, receipts: Vec::new() }
    }
}

pub fn loaded(comments: &LineComments) -> bool {
    matches!(comments.saved.phase, Phase::Read)
}

pub(super) struct Accepted {
    server: String,
    session: String,
    id: String,
    body: String,
}

impl Accepted {
    pub(super) fn heap_bytes(&self) -> usize {
        self.server.capacity() + self.session.capacity() + self.id.capacity() + self.body.capacity()
    }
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

pub(super) fn restore(lc: &mut LineComments, comments: Vec<review::Comment>) {
    for comment in comments { lc.reviews.restore(comment); }
    if let Phase::Loading { receipts, .. } = std::mem::replace(&mut lc.saved.phase, Phase::Read) {
        replay(&mut lc.reviews, receipts);
    }
    for (srv, sessions) in &mut lc.by_server {
        for (sid, session) in sessions {
            let before = session.list().len();
            session.mutate_list(|list| list.retain(|row| !lc.reviews.get(&row.id).is_some_and(|c|
                matches!(&c.snapshot, review::Snapshot::Local { local } if local.session == *sid && local.server == srv.as_str()))));
            if before != session.list().len() { lc.saved.touch(srv, sid); }
        }
    }
}
