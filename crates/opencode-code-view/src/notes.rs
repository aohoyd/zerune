//! Line comments on a code or diff view (Pierre's annotations, as Desktop's
//! `createLineCommentController` drives them): the host says which lines carry a comment and
//! what shows under a line, and hears the view's line selections and comment requests.
//!
//! The view draws a line's annotations as Pierre does: a row under it on `--diffs-comment-bg`
//! (the accent at 6%) across the number column and the code, each annotation 12 in
//! (`[data-annotation-slot] { padding: 12px }`). Split diffs stack both sides at unified width.

use rune::{El, Tx, col, el, row};
use rune_kit::diff::Side;
use opencode_ui::palette::Pal;
use opencode_ui::virtual_key::{format_u64, with_u64_key};

pub mod location;

/// Lines a selection or comment covers (Pierre's `SelectedLineRange`): from `start` to `end`,
/// either way round; in a diff, the side each end is on (`end_side` only when it differs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
    pub side: Option<Side>,
    pub end_side: Option<Side>,
}

impl LineRange {
    pub fn line(n: u32, side: Option<Side>) -> LineRange {
        LineRange { start: n, end: n, side, end_side: None }
    }

    pub fn ordered(self) -> (u32, u32) {
        (self.start.min(self.end), self.start.max(self.end))
    }

    pub fn crosses_sides(self) -> bool {
        self.end_side.is_some() && self.end_side != self.side
    }

    /// The side a comment on these lines shows under (`getSide`: `endSide ?? side ??
    /// "additions"`).
    pub fn anchor_side(self) -> Side {
        self.end_side.or(self.side).unwrap_or(Side::New)
    }

    /// The last line on one side, or the actual endpoint when crossing sides.
    pub fn anchor_line(self) -> u32 {
        // The max in packages/desktop/crates/opencode-code-view/src/notes.rs
        // can name a line that doesn't exist on the ending side.
        if self.crosses_sides() {
            self.end
        } else {
            self.start.max(self.end)
        }
    }

    /// `sameSelectedRange`.
    pub fn same(self, other: LineRange) -> bool {
        self.start == other.start
            && self.end == other.end
            && self.side == other.side
            && self.end_side.or(self.side) == other.end_side.or(other.side)
    }

    /// `lineInSelectedRange`: whether line `line` on `side` (`None` in a file) is among these.
    pub fn contains(self, line: u32, side: Option<Side>) -> bool {
        let (start, end) = self.ordered();
        if line < start || line > end {
            return false;
        }
        let Some(side) = side else { return true };
        let (first, last) = (self.side, self.end_side.or(self.side));
        match (first, last) {
            (None, None) => true,
            (Some(f), None) | (None, Some(f)) => f == side,
            (Some(f), Some(l)) if f == l => f == side,
            (Some(f), Some(l)) => (line == self.start && side == f)
                || (line == self.end && side == l)
                || (start < line && line < end),
        }
    }

    /// `formatSelectedLineLabel`: "line 3" or "lines 3-5".
    pub fn label(self) -> String {
        if self.crosses_sides() {
            let sign = |side| if side == Some(Side::Old) { "-" } else { "+" };
            return format!("{}{} → {}{}", sign(self.side), self.start, sign(self.end_side), self.end);
        }
        match self.ordered() {
            (a, b) if a == b => opencode_i18n::t!("ui.sessionReview.selection.line", line = a),
            (a, b) => opencode_i18n::t!("ui.sessionReview.selection.lines", start = a, end = b),
        }
    }
}

/// What a gesture on the view's lines told the host (Pierre's `onLineSelected` and
/// `onLineSelectionEnd`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Handoff {
    Selected(Option<LineRange>),
    Ended(Option<LineRange>),
    /// A press on the one selected line's number let go without dragging (Pierre's
    /// `pendingSingleLineUnselect`), which the view took to clear it.
    Unselected(LineRange),
}

/// The host of a view's line comments. `path` is the file the lines belong to.
pub trait LineNotes<S> {
    /// File-level notes with no corresponding line in the displayed source.
    fn file_annotations(&self, _s: &S, _p: &Pal, _path: &str) -> Vec<El> { Vec::new() }
    /// Optional per-document decorations for embedders of the Rune Kit viewer.
    fn file_header(&self, _p: &Pal, _path: &str, _collapsed: bool) -> Option<El> { None }
    fn file_action(&self, _s: &S, _p: &Pal, _file: usize) -> Option<El> { None }
    fn visible_file(&self, _s: &mut S, _file: usize) {}
    fn decorate_diff(&self, _s: &S, _p: &Pal, _doc: &crate::DiffDocState, _row: rune_kit::diff::DiffRowMeta, el: El) -> El { el }
    fn text_selection(&self, s: &mut S, viewer: &str, dragging: bool, selected: Option<(&str, LineRange, bool)>, tx: &mut Tx);
    /// The same snapshot used to decode the range, before a focus change can clear it.
    /// Hosts with range-only actions keep their existing callback.
    fn selection_changed(&self, s: &mut S, viewer: &str, change: &rune::SelectionChange, selected: Option<(&str, LineRange, bool)>, tx: &mut Tx) {
        self.text_selection(s, viewer, change.dragging(), selected, tx);
    }
    /// Changes whenever anything the other reads show for `path` changes (the rows' memos).
    fn version(&self, s: &S, path: &str) -> u64;
    /// Whether line `line` on `side` carries a saved comment (`commentedLines`).
    fn commented(&self, s: &S, path: &str, side: Side, line: u32) -> bool;
    /// Saved comment anchors (`(side, line)`) on `path`, for overview navigator ticks.
    fn commented_lines(&self, _s: &S, _path: &str) -> Vec<(Side, u32)> { Vec::new() }
    /// Fingerprint of saved comment anchors on `path` only (ignores drafts).
    fn saved_comments_version(&self, s: &S, path: &str) -> u64 { self.version(s, path) }
    /// What shows under line `line` on `side`: each annotation's content, in order.
    fn annotations(&self, s: &S, p: &Pal, path: &str, side: Side, line: u32) -> Vec<El>;
    /// Whether line `line` on `side` has any annotation, letting callers skip building [`El`] trees.
    fn has_annotations(&self, s: &S, p: &Pal, path: &str, side: Side, line: u32) -> bool {
        !self.annotations(s, p, path, side, line).is_empty()
    }
    /// The view's selection changed under a gesture, or the gesture ended.
    fn handoff(&self, s: &mut S, path: &str, h: Handoff, tx: &mut Tx);
    /// Activate a line's comment action, including Return or C on a focused file row.
    fn comment_line(&self, s: &mut S, path: &str, side: Option<Side>, line: u32, tx: &mut Tx);
    /// Whether `path` shows no comment state a `PoseOnly` scroll could replay stale: no saved
    /// comment, no selected lines, draft or comment editor, and no reveal on its way. A host
    /// that doesn't say keeps the view off the pose-only scroll path.
    fn pose_quiet(&self, s: &S, path: &str) -> bool {
        let _ = (s, path);
        false
    }
}

/// Read both ends from the same selection snapshot. A range crossing files can't be a file comment.
#[inline]
pub fn observe<S: 'static>(
    rows: El,
    viewer: String,
    notes: std::rc::Rc<dyn LineNotes<S>>,
    file: impl for<'a> Fn(&'a S, usize) -> Option<&'a str> + 'static,
) -> El {
    rows.on_selection_change(move |s: &mut S, change, tx| {
        let selected = decode_selection(change).and_then(|(f, range, backward)| {
            file(s, f).map(|path| (path.to_owned(), range, backward))
        });
        notes.selection_changed(s, &viewer, change, selected.as_ref().map(|(p, r, b)| (p.as_str(), *r, *b)), tx);
    })
}

#[inline]
fn decode_selection(change: &rune::SelectionChange) -> Option<(usize, LineRange, bool)> {
    #[cfg(target_arch = "wasm32")]
    {
        return crate::core_ops::notes_decode_selection(change);
    }
    #[cfg(not(target_arch = "wasm32"))]
    decode_selection_impl(change)
}

#[inline(never)]
pub(crate) fn decode_selection_impl(change: &rune::SelectionChange) -> Option<(usize, LineRange, bool)> {
    let sel = change.selection().filter(|_| !change.dragging())?;
    let mut texts = sel.texts().iter().filter(|t| t.is_selected());
    let first = texts.next()?;
    let last = texts.next_back().unwrap_or(first);
    let (f, side, start) = decode(first.key()?)?;
    let (end_file, end_side, end) = decode(last.key()?)?;
    if f != end_file {
        return None;
    }
    Some((f, LineRange { start, end, side, end_side: end_side.filter(|_| side != end_side) }, sel.backward()))
}

#[inline]
pub fn text_key(file: usize, side: Option<Side>, line: u32) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        return crate::core_ops::notes_text_key(file, side, line);
    }
    #[cfg(not(target_arch = "wasm32"))]
    text_key_impl(file, side, line)
}

pub(crate) fn text_key_impl(file: usize, side: Option<Side>, line: u32) -> String {
    let side = match side {
        None => ":file:",
        Some(Side::Old) => ":old:",
        Some(Side::New) => ":new:",
    };
    let (mut file_buf, mut line_buf) = ([0u8; 20], [0u8; 20]);
    ["source:", format_u64(file as u64, &mut file_buf), side, format_u64(u64::from(line), &mut line_buf)].concat()
}

fn decode(key: &str) -> Option<(usize, Option<Side>, u32)> {
    let mut parts = key.strip_prefix("source:")?.split(':');
    let file = parts.next()?.parse().ok()?;
    let side = match parts.next()? {
        "file" => None,
        "old" => Some(Side::Old),
        "new" => Some(Side::New),
        _ => return None,
    };
    Some((file, side, parts.next()?.parse().ok()?))
}

/// `--diffs-comment-bg`: `background-bg-accent` at 6% over the code's background, laid as CSS
/// lays it.
#[inline]
pub fn comment_bg(p: &Pal) -> rune::Color {
    #[cfg(target_arch = "wasm32")]
    {
        return crate::core_ops::notes_comment_bg(p);
    }
    #[cfg(not(target_arch = "wasm32"))]
    comment_bg_impl(p)
}

pub(crate) fn comment_bg_impl(p: &Pal) -> rune::Color {
    opencode_ui::palette::over(p.code_bg, p.bg_accent, 0.06)
}

/// A line's annotation row: the number column's width of comment background, then the
/// annotations, each 12 in (`[data-line-annotation]`, `[data-gutter-buffer='annotation']`).
#[inline]
pub fn annotation_row(p: &Pal, gutter_w: f32, items: Vec<El>) -> El {
    #[cfg(target_arch = "wasm32")]
    {
        return crate::core_ops::notes_annotation_row(p, gutter_w, items);
    }
    #[cfg(not(target_arch = "wasm32"))]
    annotation_row_impl(p, gutter_w, items)
}

pub(crate) fn annotation_row_impl(p: &Pal, gutter_w: f32, items: Vec<El>) -> El {
    row()
        .key("annotation")
        .w_full()
        .items_stretch()
        .fill(comment_bg_impl(p))
        .child(el().key("buffer").w(gutter_w).self_stretch())
        .child(annotation_slots_impl(items))
}

/// The annotations of one line, one under another, each in its 12-point slot.
#[inline]
pub fn annotation_slots(items: Vec<El>) -> El {
    #[cfg(target_arch = "wasm32")]
    {
        return crate::core_ops::notes_annotation_slots(items);
    }
    #[cfg(not(target_arch = "wasm32"))]
    annotation_slots_impl(items)
}

pub(crate) fn annotation_slots_impl(items: Vec<El>) -> El {
    col()
        .key("slots")
        .grow(1.0)
        .min_w(0.0)
        .children(items.into_iter().enumerate().map(|(i, item)| with_u64_key("slot-", i as u64, |k| col().key(k)).w_full().padding(12.0).child(item)))
}

/// A diff's selected lines as a comment's: each end's line and side, the end's only when it
/// differs.
pub fn diff_range(sel: rune_kit::diff::LineRange) -> LineRange {
    let end_side = (sel.end.side != sel.start.side).then_some(sel.end.side);
    LineRange { start: sel.start.line, end: sel.end.line, side: Some(sel.start.side), end_side }
}
