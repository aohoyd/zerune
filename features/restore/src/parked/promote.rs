use opencode_kit::servers::{ServerKey, TabKey};

// packages/desktop/features/restore/src/parked.rs checks tab ownership by route ID.
// The session composer itself uses the server-scoped key from packages/app/src/shell/tabs/tabs.tsx.
pub(super) fn upload_composer_key(server: &ServerKey, id: &str) -> Option<String> {
    (!id.starts_with("draft_") && TabKey::parse(id).is_none())
        .then(|| TabKey::session(server.clone(), id).composer_key())
}

impl crate::Restore {
    pub fn promote_session_draft(host: &mut dyn crate::RestoreHost, server: &ServerKey, draft: &str, id: &str) {
        let session = TabKey::session(server.clone(), id).composer_key();
        host.restore_mut().promote_parked_draft(draft, &session);
        // A background upload can finish between parking the draft and receiving the session ID.
        for path in super::take_parked_uploads(host.window_id(), server, draft) {
            super::push_parked_upload(host.window_id(), server, &session, path);
        }
    }

    pub fn promote_parked_draft(&mut self, draft: &str, session: &str) {
        if let Some(text) = self.drafts.remove(draft) { self.drafts.insert(session.into(), text); }
        if let Some(parked) = self.parked.remove(draft) { self.parked.insert(session.into(), parked); }
        if let Some(edit) = self.edits.remove(draft) { self.edits.insert(session.into(), edit); }
    }
}
