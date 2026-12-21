use opencode_kit::servers::ServerKey;

impl<C> super::Attach<C> {
    /// Upload checks and completion both use the route ID within the owning server.
    pub fn promote_uploads(&mut self, server: &ServerKey, draft: &str, session: &str) {
        if !self.has_pending_uploads_for(server, Some(draft)) {
            return;
        }
        for run in self.runner.runs.values_mut() {
            if run.server == *server && run.draft.as_deref() == Some(draft) {
                run.draft = Some(session.to_owned());
            }
        }
    }
}
