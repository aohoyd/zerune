//! Keep exposed context when replacing the patch fragments of a Review excerpt.
use super::state::DiffDocState;
use rune_kit::diff::{EXPAND_STEP, Expand, Hunk, Side};

fn exposed(doc: &DiffDocState, file: usize, len: u32) -> Vec<(usize, Expand)> {
    let hunks = &doc.files()[file].hunks;
    let mut previous = Vec::new();
    for gap in 0..=hunks.len() {
        let start = gap.checked_sub(1).map_or(1, |i| hunks[i].end_u64(Side::New) as u32);
        let end = hunks.get(gap).map_or_else(|| len.saturating_add(1), |h| h.first(Side::New));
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
    previous
}

impl DiffDocState {
    pub fn reveal_review_gap(&mut self, file: usize, gap: usize, how: Expand) -> bool {
        let fetch = self.state.request_expand(file, gap, how);
        if self.find_open() {
            self.refind();
        }
        fetch
    }

    /// Only the projected lines change. The hunk slots and all ordinary
    /// context gaps retain their identity across the Rune Kit file swap.
    pub fn replace_review_hunks(&mut self, file: usize, slot: usize, parts: Vec<Hunk>) {
        let selection = self.selection();
        let only = self.only();
        let folded: Vec<_> = (0..self.files().len()).filter(|&f| self.collapsed(f)).collect();
        let last = slot + parts.len();
        let attached: Vec<_> = (0..self.files().len())
            .filter_map(|f| {
                let text = self.state.attached_text(f);
                let len = self.files()[f].new_len().or_else(|| text.map(|s| s.lines().count() as u32))?;
                Some((f, text.cloned(), exposed(self, f, len)))
            })
            .collect();
        // Release the syntax viewer’s shared file handle before taking ownership.
        // Keep its source buffers and reattach them in one layout pass.
        self.syntax.clear_files();
        let mut files = self.state.take_files();
        for (dest, part) in files[file].hunks[slot..last].iter_mut().zip(parts) {
            *dest = part;
        }
        self.state.set_files(files);
        self.syntax.set_files(self.state.shared_files());
        self.syntax.invalidate_for_files(file, &[]);
        self.plus_drag = Default::default();
        self.heights.clear();
        self.overview.clear();
        self.find.clear_slab();
        self.state.show_only(only);
        self.state.attach_file_texts(attached.iter().filter_map(|(f, text, _)| Some((*f, text.clone()?))));
        for (f, _, gaps) in attached {
            for (gap, how) in gaps {
                self.state.expand(f, gap, how);
            }
        }
        // The placeholder still covers everything hidden. Any actual gap
        // inside this interval is now visible, including a partial step.
        for gap in slot..=last {
            self.state.expand(file, gap, Expand::All);
        }
        for f in folded {
            self.state.set_collapsed(f, true);
        }
        self.state.set_selection(
            selection.filter(|s| [s.start, s.end].iter().all(|l| self.row_of_line(s.file, l.side, l.line).is_some())),
        );
        if self.find_open() {
            self.refind();
        }
    }

    /// Share the canonical document's source with the ordered view, including its byte cap.
    pub fn attach_review_text(&mut self, file: usize, text: std::sync::Arc<str>) {
        self.attach_shared_text(file, text, Some(self.state.visible_file()));
    }
}

pub fn line_count(hidden: u32) -> String {
    if hidden == 1 { "1 line".to_owned() } else { format!("{hidden} lines") }
}
