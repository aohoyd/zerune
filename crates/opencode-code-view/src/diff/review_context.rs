//! Continuous Review uses the renderer’s public fold events to refold one interval.
use super::state::DiffDocState;
use rune_kit::diff::{EXPAND_STEP, Expand, Side};

#[derive(Clone, Copy)]
pub enum Action {
    Reveal(Expand),
    Around,
    Refold,
}

/// Rune Kit folds all gaps when detaching a file. Replay the other exposed edges
/// of this file only. The shared source and other files never leave the viewer.
fn refold(doc: &mut DiffDocState, file: usize, target: usize) {
    let Some(text) = doc.state.attached_text(file) else { return };
    let hunks = &doc.files()[file].hunks;
    let mut previous = Vec::new();
    for gap in 0..=hunks.len() {
        if gap == target {
            continue;
        }
        let start = gap.checked_sub(1).map_or(1, |i| hunks[i].end_u64(Side::New) as u32);
        let end = hunks.get(gap).map_or_else(|| text.lines().count() as u32 + 1, |h| h.first(Side::New));
        let Some(hidden) = doc.hidden(file, gap) else { continue };
        let shown = end.saturating_sub(start).saturating_sub(hidden);
        if shown == 0 {
            continue;
        }
        if hidden == 0 {
            previous.push((gap, Expand::All));
            continue;
        }
        let mut top = 0;
        while top < shown && doc.row_of_line(file, Side::New, start + top).is_some() {
            previous.push((gap, Expand::Down));
            top += EXPAND_STEP;
        }
        for _ in (top..shown).step_by(EXPAND_STEP as usize) {
            previous.push((gap, Expand::Up));
        }
    }
    if let Some(text) = doc.state.detach_file_text(file) {
        doc.state.attach_file_text(file, text);
        for (gap, how) in previous {
            doc.state.expand(file, gap, how);
        }
    }
}

/// Returns whether the host needs to provide the current working text.
pub fn apply(doc: &mut DiffDocState, file: usize, gap: usize, action: Action, shift: bool) -> bool {
    let fetch = match action {
        Action::Refold => {
            refold(doc, file, gap);
            false
        }
        _ if shift => doc.state.request_expand(file, gap, Expand::All),
        Action::Around => doc.state.request_expand_around(file, gap),
        Action::Reveal(how) => doc.state.request_expand(file, gap, how),
    };
    if doc.find_open() {
        doc.refind();
    }
    fetch
}

impl DiffDocState {
    /// Share the canonical document's source with the ordered view, including its byte cap.
    pub fn attach_review_text(&mut self, file: usize, text: std::sync::Arc<str>) {
        self.attach_shared_text(file, text, Some(self.state.visible_file()));
    }
}
