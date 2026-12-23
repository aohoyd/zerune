//! A queue with its own actions can use the same preview and accessible label as
//! packages/desktop/features/inbox/src/queue/view/row/parts.rs.
use super::super::{Preview, Row, label::queue_preview};
use super::preview::{counts_label, row_a11y_label, words_body};
use opencode_kit::model::PromptComment;
use opencode_ui::{palette::Pal, style::UI};
use rune::{El, row, text};

impl Preview {
    pub fn from_comment(comment: &PromptComment) -> Option<Self> {
        queue_preview(std::slice::from_ref(comment))
    }
}

impl Row {
    /// Available width excludes the host's fixed actions, which stay mounted on hover.
    pub fn summary(&self, p: &Pal, width: f32) -> El {
        let counts = counts_label(self);
        let show_counts = !counts.is_empty() && (!self.text.is_empty() || self.preview.is_some());
        let reserved = if show_counts {
            rune::text::measure(&counts, &[], UI, None).0.ceil() + 8.0
        } else {
            0.0
        };
        let slot = (width - reserved).max(72.0);
        let words = words_body(
            p, self, false, &counts, row().grow(1.0).shrink().min_w(0.0).a11y_hidden(),
            slot, slot, true,
        );
        row().grow(1.0).shrink().min_w(0.0).center_y().gap(8.0)
            .role("group").label(row_a11y_label(self, &counts))
            .child(words)
            .children(show_counts.then(|| text(counts).font(UI).color(p.faint).shrink().truncate().a11y_hidden()))
    }
}
