impl crate::Restore {
    pub fn promote_parked_draft(&mut self, draft: &str, session: &str) {
        if let Some(text) = self.drafts.remove(draft) { self.drafts.insert(session.into(), text); }
        if let Some(parked) = self.parked.remove(draft) { self.parked.insert(session.into(), parked); }
        if let Some(edit) = self.edits.remove(draft) { self.edits.insert(session.into(), edit); }
    }
}
