use crate::{App, Route, tabs::Tab};

impl App {
    /// The draft the open page shows becomes session `id`'s tab, in its place (Desktop's
    /// `prepareSession`). The draft's id, or None when no draft is open.
    pub(crate) fn promote_draft(&mut self, id: &str, directory: &str) -> Option<String> {
        let Route::Draft(draft) = (*self.route).clone() else { return None };
        self.promote_draft_tab(&draft, id, directory).then_some(draft)
    }

    pub(crate) fn promote_draft_tab(&mut self, draft: &str, id: &str, directory: &str) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.is_draft() && t.id == draft) else { return false };
        if self.tab_layout() == crate::layout_state::TabLayout::Inbox {
            // Inbox keeps no session tabs; drop the draft slot once its session starts (`opencode#66496`).
            self.tabs.remove(idx);
        } else {
            self.tabs[idx] = Tab::session(id, "", directory);
        }
        self.forget_draft_history(draft);
        self.save_tabs();
        true
    }

    /// A start failed: session `id`'s tab turns back into draft `draft` in its place (the
    /// promotion's rollback), or comes back at the end while its page is still showing.
    pub(crate) fn demote_session(&mut self, id: &str, draft: &str, directory: &str) {
        let back = Tab::draft(draft, directory);
        match self.tabs.iter_mut().find(|t| t.id == id) {
            Some(tab) => *tab = back,
            None if self.route == Route::here(id.to_owned()) => self.tabs.push(back),
            None => return,
        }
        self.save_tabs();
    }
}
