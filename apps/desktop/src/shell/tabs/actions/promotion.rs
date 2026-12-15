use crate::{App, Route, tabs::Tab};

impl App {
    /// The draft the open page shows becomes session `id`'s tab, in its place (Desktop's
    /// `prepareSession`). The draft's id, or None when no draft is open.
    pub(crate) fn promote_draft(&mut self, id: &str, directory: &str, tx: &mut rune::Tx) -> Option<String> {
        let Route::Draft(draft) = (*self.route).clone() else { return None };
        if !self.promote_draft_tab(&draft, id, directory) { return None; }
        crate::view::sidebar::rows::start_at_top(self, tx);
        Some(draft)
    }

    pub(crate) fn promote_draft_tab(&mut self, draft: &str, id: &str, directory: &str) -> bool {
        crate::plugin_host::services::comments::reviews::promote(self, draft, id);
        let Some(idx) = self.tabs.iter().position(|t| t.is_draft() && t.id == draft) else { return false };
        self.tabs[idx] = Tab::session(id, "", directory);
        self.promote_draft_blobs(draft, id);
        self.forget_draft_history(draft);
        crate::view::forget_editor_scroll(self, draft);
        self.save_tabs();
        true
    }

    /// A start failed: session `id`'s tab on `server` turns back into draft `draft` in its place
    /// (the promotion's rollback), or comes back at the end while its page is still showing.
    pub(crate) fn demote_session(&mut self, server: &opencode_kit::servers::ServerKey, id: &str, draft: &str, directory: &str) {
        crate::plugin_host::services::comments::reviews::promote(self, id, draft);
        let back = Tab::draft(draft, directory).on(server.clone());
        match self.tabs.iter_mut().find(|t| !t.is_draft() && t.server == *server && t.id == id) {
            Some(tab) => *tab = back,
            None if matches!(&*self.route, Route::Session { server: s, id: r } if s == server && r == id) => self.tabs.push(back),
            None => return,
        }
        self.save_tabs();
    }


}

pub(crate) fn clear_draft_picks(s: &mut App, draft: &str) {
    crate::pickers::access::forget_draft(s, draft);
    #[cfg(not(target_arch = "wasm32"))]
    crate::session::agents::clear_opencode_seed(s, draft);
}

pub(crate) fn promote_picks(s: &mut App, draft: &str, id: &str) {
    clear_draft_picks(s, draft);
    s.composer_ext.pickers.promote_draft(draft, id);
    crate::pickers::saved::save(s, draft);
    crate::pickers::saved::save(s, id);
}

pub(crate) fn forget_expired(app: &mut App, expired: &[String]) {
    let scope = crate::servers::runtime::active(app).scope();
    for draft in expired {
        #[cfg(not(target_arch = "wasm32"))]
        crate::session::agents::forget_draft_pick(app, draft);
        crate::plugin_host::services::comments::reviews::forget_draft(scope.as_str(), draft);
    }
}
