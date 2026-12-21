//! Incremental updates for embedders that project messages from their own event streams.
use super::{Assistant, Message, Transcript};

impl Transcript {
    /// Append in delivery order, keeping the message and turn indices warm.
    pub fn push_indexed(&mut self, message: Message) -> usize {
        let at = self.messages.len();
        let index = self.index.get_mut();
        let synced = index.is_synced(&self.messages, self.structural_rev);
        self.messages.push(message);
        self.advance_structural_rev();
        self.index
            .get_mut()
            .on_push(synced, &self.messages, self.structural_rev);
        at
    }

    /// Edit one hot reply in place. The caller preserves the message ID.
    pub fn edit_assistant_at<R>(
        &mut self,
        at: usize,
        edit: impl FnOnce(&mut Assistant) -> R,
    ) -> Option<R> {
        let index = self.index.get_mut();
        index.ensure_synced(&self.messages, self.structural_rev);
        let Message::Assistant(a) = self.messages.get_mut(at)? else {
            return None;
        };
        let open = (a.completed.is_none(), a.has_error());
        let result = edit(a);
        if open != (a.completed.is_none(), a.has_error()) {
            index.on_step_open_changed(true, at, &self.messages, self.structural_rev);
        }
        index.on_assistant_text_changed(true, at, &self.messages, self.structural_rev);
        Some(result)
    }
}
