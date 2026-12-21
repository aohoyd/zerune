//! Where a terminal quote's comment editor stands: beside the rows the quote came from, as
//! official's does (`packages/gui-plugins/src/terminal/quote.tsx:112-122` hands the composer an
//! anchor; `quote-machine.ts` `anchorOf`, `selectQuoteSourcePlace` and `quotePosition` place it
//! from the selection's first and last cells, inside the terminal's bounds).

use rune::{El, el};
use terminal::TerminalSnapshot;

/// The mark the editor measures from: the top left of the first quoted row.
pub const ORIGIN_KEY: &str = "terminal-quote-origin";

/// The quoted rows' place, for the comment editor (`ComposerQuoteAnchor`).
#[derive(Clone, Debug, PartialEq)]
pub struct QuotePlace {
    /// The element the editor stays inside: the terminal's pane (`quotePosition`'s `bounds`).
    pub bounds: &'static str,
    /// The element `boxes` are measured from.
    pub origin: &'static str,
    /// One row: its selected cells' box. More rows: the first and the last row at the column
    /// the selection ends in, which the editor is centred on (`quotePosition`'s `center`).
    pub boxes: Vec<[f32; 4]>,
    /// The selection is one row: the editor goes above it, else below its end.
    pub single: bool,
}

/// Where the quoted rows stood when they were read (`QuoteSource`, `quote-machine.ts:46-52`):
/// the first row in the view, the rows scrolled above the view, the bytes written so far and
/// the grid's size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct QuoteSource {
    row: u16,
    offset: u64,
    written: u64,
    grid: (u16, u16),
}

impl QuoteSource {
    #[inline]
    pub(crate) fn matches_snap(self, snap: &TerminalSnapshot) -> bool {
        self.written == snap.written && self.grid == (snap.cols, snap.rows)
    }
}

impl crate::TerminalTab {
    /// Track the rows as soon as the selection settles so the offer and the
    /// active editor can share the same mark while the grid stays valid.
    pub fn quote_source(&self) -> Option<QuoteSource> {
        self.quote_source.get().filter(|s| s.matches_snap(&self.session.peek()))
    }

    /// Keep a mark in the grid for the host overlay. Its size is one measured
    /// cell, so these boxes stay in grid units until the host reads the mark.
    pub fn track_selection(&mut self) -> Option<QuotePlace> {
        if self.drag.get().is_selecting() {
            return None;
        }
        let (source, place) = place(&self.session.peek())?;
        self.quote_source.set(Some(source));
        Some(place)
    }

    pub fn forget_selection_origin(&mut self) {
        self.quote_source.set(None);
    }
}

/// Track both ends. The anchor in packages/desktop/features/terminal-surface/src/grid/mod.rs
/// stays fixed when a drag grows from spaces into text, leaving the action hidden.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Selection {
    pub start: u16,
    pub top: u16,
    pub end: u16,
    pub bottom: u16,
}

pub(crate) fn selection(snap: &TerminalSnapshot) -> Option<Selection> {
    let mut spans = snap.screen_rows.iter().enumerate().flat_map(|(r, row)| {
        row.bg_spans.iter().filter(|s| s.selected).map(move |s| (r as u16, s))
    });
    let (top, first) = spans.next()?;
    let (bottom, last) = spans.next_back().unwrap_or((top, first));
    Some(Selection { start: first.start_col, top, end: last.end_col, bottom })
}

/// The selection's place in `snap`.
fn place(snap: &TerminalSnapshot) -> Option<(QuoteSource, QuotePlace)> {
    let Selection { top, start, bottom, end } = selection(snap)?;
    let single = top == bottom;
    let end_x = f32::from(end);
    let boxes = if single {
        vec![[f32::from(start), 0.0, f32::from(end.saturating_sub(start)), 1.0]]
    } else {
        vec![[end_x, 0.0, 0.0, 1.0], [end_x, f32::from(bottom - top), 0.0, 1.0]]
    };
    let source = QuoteSource { row: top, offset: snap.scrollbar.offset, written: snap.written, grid: (snap.cols, snap.rows) };
    Some((source, QuotePlace { bounds: super::VIEWPORT_KEY, origin: ORIGIN_KEY, boxes, single }))
}

/// The mark follows the first quoted row as it scrolls. Output or a resize
/// can move or evict the rows, so drop the mark and let the active editor
/// pin to the pane edge with an excerpt of the selection.
pub(super) fn origin(snap: &TerminalSnapshot, source: QuoteSource, cell_w: f32, cell_h: f32, row_offset: u16) -> Option<El> {
    if source.written != snap.written || source.grid != (snap.cols, snap.rows) {
        return None;
    }
    let row = i64::from(source.row) + source.offset as i64 - snap.scrollbar.offset as i64 - i64::from(row_offset);
    Some(el().key(ORIGIN_KEY).absolute(0.0, row as f32 * cell_h).size(cell_w, cell_h).inert())
}
