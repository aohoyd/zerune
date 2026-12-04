use super::{Log, State};

impl Log {
    /// Whether an existing outbox send still owns this review note.
    pub fn pending_comment(&self, session: &str, id: &str) -> bool {
        self.sent.iter().any(|sent| {
            sent.session == session
                && matches!(sent.state(), State::Waiting | State::Sending | State::Unconfirmed)
                && sent.prompt.as_ref().is_some_and(|p| p.comments.iter().any(|c| {
                    c.note().and_then(|n| n.review_comment_id.as_deref()) == Some(id)
                }))
        })
    }
}
