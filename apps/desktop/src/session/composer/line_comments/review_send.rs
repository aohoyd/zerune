//! PR/MR comments follow packages/app/src/composer/submit.ts for delivery. The
//! review keeps the source record after its individual attachment has been consumed.

use super::{LINE_COMMENTS, review};
use crate::{App, Source};
use opencode_kit::model::{NoteComment, PromptComment};
use rune::Tx;

// Use the reviewed revision for both a draft attachment and an immediate send.
pub(super) fn hosted_note(comment: &review::Comment) -> Option<NoteComment> {
    let review::Snapshot::Hosted { review: owner, base, head } = &comment.snapshot else { return None };
    let subject = match &comment.placement {
        review::Placement::File { .. } | review::Placement::Line { .. } => return None,
        review::Placement::General => owner.url.clone(),
        review::Placement::Reply { thread_id } => format!("{} · thread {thread_id}", owner.url),
        review::Placement::Inline {
            old_path,
            new_path,
            side,
            start_line,
            end_line,
        } => {
            let (path, revision) = match side {
                review::Side::Old => (old_path, base),
                review::Side::New => (new_path, head),
            };
            format!(
                "{} · {path}:{start_line}-{end_line} @ {revision}",
                owner.url
            )
        }
    };
    Some(NoteComment {
        review_comment_id: Some(comment.id.clone()),
        origin: "review".into(),
        label: subject.clone(),
        subject,
        comment: comment.body.clone(),
        ..Default::default()
    })
}

impl App {
    /// Sends one local comment in its owning session without attaching the current checkout's
    /// file contents (the request can be a different revision, a fork, or a deleted file).
    pub(crate) fn send_review_comment(&mut self, id: &str, tx: &mut Tx) -> bool {
        let Some(comment) = self.kernel.slots.get(&LINE_COMMENTS).reviews.get(id) else {
            return false;
        };
        let review::Snapshot::Hosted { review: owner, .. } = &comment.snapshot else { return false };
        let server = crate::servers::runtime::active(self);
        if self.active_session_id() != Some(&owner.session)
            || server.scope().as_str() != owner.server
            || self.opening.is_some()
            || self.composer_ext.attach.has_pending_uploads_for(server, Some(&owner.session))
            || self.kernel.slots.get(&crate::add_menu::ADD_MENU).shell()
            || crate::dictation::is_active(self)
            || self.unsent.pending_comment(&owner.session, id)
        {
            return false;
        }
        let Some(note) = hosted_note(comment) else { return false };
        let quotes = self.kernel.slots.get_mut(&crate::quote::QUOTE);
        // A rejected outbox send may already have restored this attachment.
        let restored = quotes
            .items
            .iter()
            .find(|q| {
                q.comment
                    .note()
                    .and_then(|n| n.review_comment_id.as_deref())
                    == Some(id)
            })
            .map(|q| q.key);
        // The card may have been edited after a failed send restored its old attachment.
        let key = quotes.push(note);
        let sent = self.send_comment(key, false, None, tx);
        let quotes = self.kernel.slots.get_mut(&crate::quote::QUOTE);
        quotes.remove(key);
        if sent.is_some() && let Some(previous) = restored {
            quotes.remove(previous);
        }
        if matches!(sent, Some(None)) && matches!(*self.source, Source::Fixture) {
            self.kernel
                .slots
                .get_mut(&LINE_COMMENTS)
                .reviews
                .step(id, review::Event::Send);
        }
        sent.is_some()
    }
}

/// Apply receipts against the outgoing payload, even when the user has switched tabs.
pub(crate) fn accept_review_comments(
    store: &mut super::LineComments,
    server: &str,
    session: &str,
    comments: &[PromptComment],
) {
    for note in comments.iter().filter_map(PromptComment::note) {
        if note.origin == "review" && let Some(id) = &note.review_comment_id {
            super::saved::accepted(store, server, session, id, &note.comment);
        }
    }
}

pub(crate) fn receipt(app: &mut App, id: &str, result: opencode_feature_inbox::send_failed::SendResult) {
    use opencode_feature_inbox::send_failed::SendResult;
    if result == SendResult::Accepted
        && let Some(sent) = app.unsent.get(id)
        && let Some(prompt) = &sent.prompt
    {
        let server = crate::servers::runtime::active(app).scope();
        accept_review_comments(
            &mut app.kernel.slots.get_mut(&crate::line_comments::LINE_COMMENTS),
            server.as_str(), &sent.session, &prompt.comments,
        );
    }
    crate::line_comments::local::receipt(app, id, result);
}
