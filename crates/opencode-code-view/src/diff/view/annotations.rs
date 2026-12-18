//! packages/desktop/crates/opencode-code-view/src/diff/view.rs reserves half the
//! row even when the opposite side is empty. This squeezes review actions and
//! rewraps threads on mode changes. Keep the side visible in the gutter instead.

use super::{COUNT_TY, DiffDocState, DiffRowMeta, El, Pal, col, row, text};
use crate::notes::{annotation_row, annotation_slots, comment_bg};
use rune_kit::diff::DiffMode;

pub(super) fn inset(mode: DiffMode, gutter: f32) -> f32 {
    // rune-kit-core/src/diff/view/rows.rs: annotation_gutter_w includes one
    // 3pt bar and either one (split) or two (unified) number cells.
    const BAR: f32 = 3.0;
    match mode {
        DiffMode::Split => gutter + (gutter - BAR),
        DiffMode::Unified => gutter,
    }
}

pub(super) fn line(
    pal: &Pal, doc: &DiffDocState, meta: DiffRowMeta, gutter: f32, old: Vec<El>, new: Vec<El>,
) -> El {
    let width = inset(doc.mode(), gutter);
    if doc.mode() != DiffMode::Split || doc.single_column(meta.file).is_some() {
        return annotation_row(pal, width, old.into_iter().chain(new).collect());
    }

    let mut stack = col().key("annotation").w_full().fill(comment_bg(pal));
    for (key, arrow, number, items) in [
        ("old", "←", meta.old_line, old),
        ("new", "→", meta.new_line, new),
    ] {
        let Some(n) = number.filter(|_| !items.is_empty()) else { continue };
        let marker = row().key("buffer").w(width).pt(12.0).justify_end()
            .child(text(format!("{arrow} {n}")).font(COUNT_TY).color(pal.muted));
        stack = stack.child(row().key(key).w_full().items_start()
            .child(marker).child(annotation_slots(items)));
    }
    stack
}
