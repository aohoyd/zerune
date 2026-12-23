//! Keep a projected row at its measured height, including the part above the viewport.
//! In packages/desktop/crates/opencode-code-view/src/diff/view.rs a card is a child
//! of the line or file header, so its offset can change even when its row survives.
use opencode_code_view::{DiffDocState, HEADER_H};
use rune::memo;
use rune_kit::diff::{DiffRowKind, DiffRowMeta, LineKind, LineRef, Side};
use std::rc::{Rc, Weak};

pub struct Position {
    scope: String,
    path: String,
    index: usize,
    line: Option<LineRef>,
    y: f32,
    card: Option<(String, f32)>,
    top: f32,
    inset: f32,
}

impl Position {
    pub(super) fn capture(review: &super::SessionReview, scope: String) -> Option<Box<Self>> {
        let doc = review.display();
        // A first memo read can miss until the next layout pass, after the old
        // projection is gone. The mounted samples already have painted bounds.
        let marker = review.git.marker.get();
        let offset = doc.scroll_offset().unwrap_or_default();
        let viewport = marker.map(|m| m.bounds.get()).filter(|r| r[3] > 0.)
            .or_else(|| memo::layout(&scope))?;
        let top = viewport[1] + offset;
        let inset = if doc.sticky_file().is_some() {
            HEADER_H
        } else {
            0.
        };
        let samples = marker.map(|m| m.samples.borrow());
        for index in doc.visible_rows() {
            let row = doc.row_meta(index)?;
            let painted = samples.as_ref().and_then(|rows| {
                rows.iter().filter_map(Weak::upgrade)
                    .find(|r| r.index == index && r.rev == doc.keys_rev() && r.rect.get()[3] > 0.)
                    .map(|r| (r.rect.get(), viewport[1]))
            });
            let Some((rect, origin)) = painted.or_else(|| memo::layout_in(&scope, &key(doc, row)).map(|r| (r, top))) else {
                continue;
            };
            let y = rect[1] - origin;
            if y + rect[3] <= inset || y >= viewport[3] || matches!(row.kind, DiffRowKind::Gap(_)) {
                continue;
            }
            let line = row
                .new_line
                .map(|n| LineRef::new(Side::New, n))
                .or_else(|| row.old_line.map(|n| LineRef::new(Side::Old, n)));
            return Some(Box::new(Self {
                scope,
                path: doc.files()[row.file].path().into(),
                index: row.file,
                line,
                y,
                card: None,
                top,
                inset,
            }));
        }
        None
    }

    /// Resolve the first painted line below the sticky header for keyboard navigation.
    pub fn line_row(&self, doc: &DiffDocState) -> Option<usize> {
        let line = self.line?;
        doc.row_of_line(self.index, line.side, line.line)
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// Only ids still in the incoming annotations are eligible for restoration.
    pub fn keep_card(&mut self, id: &str) -> bool {
        for prefix in ["review-note-", "line-comment-"] {
            let key = format!("{prefix}{id}");
            if let Some([_, y, _, h]) = memo::layout_in(&self.scope, &key)
                && y <= self.top + self.inset
                && self.top + self.inset < y + h
            {
                self.card = Some((key, y - self.top));
                return true;
            }
        }
        false
    }

    pub(super) fn file(&self, before: &DiffDocState, after: &DiffDocState) -> Option<usize> {
        if let Some(file) = after.file_index(&self.path) {
            return Some(file);
        }
        // The next surviving file, or the preceding one when the tail was deleted.
        let paths: std::collections::HashMap<_, _> = after
            .files()
            .iter()
            .enumerate()
            .map(|(i, file)| (file.path(), i))
            .collect();
        let files = before.files();
        files
            .iter()
            .skip(self.index + 1)
            .chain(files.iter().take(self.index).rev())
            .find_map(|file| paths.get(file.path()).copied())
    }

    pub(super) fn resolve(self, doc: &DiffDocState, file: usize) -> Option<(String, f32)> {
        if doc.files().get(file)?.path() != self.path {
            return None;
        }
        let root = format!("{}/scroll-scroll-area/scroll/rows", self.scope);
        let header = format!("{root}/df{file}");
        if doc.collapsed(file) {
            return Some((header, self.y.max(-HEADER_H + 1.)));
        }
        let row = self.line.and_then(|line| nearest(doc, file, line));
        let target = match row {
            Some(m) => format!("{root}/{}", key(doc, m)),
            None if self.line.is_some() => return Some((header, 0.)),
            None => header,
        };
        match self.card {
            Some((card, delta)) => Some((format!("{target}/{card}"), delta)),
            None if self.line.is_some_and(|line| doc.row_of_line(file, line.side, line.line).is_none()) => Some((target, self.inset)),
            None => Some((target, self.y)),
        }
    }
}

fn nearest(doc: &DiffDocState, file: usize, line: LineRef) -> Option<DiffRowMeta> {
    if let Some(i) = doc.row_of_line(file, line.side, line.line) {
        return doc.row_meta(i);
    }
    (0..doc.row_count())
        .filter_map(|i| doc.row_meta(i))
        .filter(|m| m.file == file)
        .filter_map(|row| {
            let n = if line.side == Side::New {
                row.new_line
            } else {
                row.old_line
            }?;
            Some((n.abs_diff(line.line), row))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, row)| row)
}

// Rune Kit diff/state/layout.rs (key_kind_n): split pairs use the removed
// line's key. Expanded context has no matching hunk and uses the old number.
fn key(doc: &DiffDocState, row: DiffRowMeta) -> String {
    let f = row.file;
    match row.kind {
        DiffRowKind::Gap(n) => format!("df{f}.g{n}"),
        DiffRowKind::FileNote => format!("df{f}.note"),
        DiffRowKind::Line => {
            if let Some(n) = row.old_line {
                let hunks = &doc.files()[f].hunks;
                let i = hunks.partition_point(|h| h.end_u64(Side::Old) <= u64::from(n));
                let removed = row.new_line.is_none()
                    || hunks.get(i).is_some_and(|h| {
                        h.lines
                            .iter()
                            .any(|l| l.number(Side::Old) == Some(n) && l.kind == LineKind::Removed)
                    });
                let tag = if removed { 'o' } else { 'c' };
                format!("df{f}.{tag}{n}")
            } else {
                format!("df{f}.n{}", row.new_line.unwrap_or_default())
            }
        }
        _ => format!("df{f}"),
    }
}

// A remounted virtual list may measure formerly estimated rows above the
// reader differently. Keep one painted row as well as the raw scroll offset.
pub(super) struct Marker {
    bounds: rune::Live<[f32; 4]>,
    row: std::cell::Cell<Option<(u64, usize, f32)>>,
    samples: std::cell::RefCell<[Weak<Sample>; 64]>,
}

struct Sample {
    rev: u64,
    index: usize,
    rect: rune::Live<[f32; 4]>,
}

impl super::SessionReview {
    /// Place the virtual row immediately below the sticky file header.
    pub fn reveal_review_row(&self, scope: &str, row: DiffRowMeta, tx: &mut rune::Tx) {
        let name = key(self.display(), row);
        tx.scroll_key_to(format!("{scope}/scroll-scroll-area/scroll/rows/{name}"), HEADER_H);
    }

    pub fn review_comment_row(&self, path: &str, at: Option<LineRef>) -> Option<String> {
        let doc = self.display();
        let file = doc.file_index(path)?;
        if doc.collapsed(file) || doc.only().is_some_and(|only| only != file) {
            return None;
        }
        Some(at.and_then(|line| doc.row_of_line(file, line.side, line.line))
            .and_then(|i| doc.row_meta(i))
            .map_or_else(|| format!("df{file}"), |row| key(doc, row)))
    }

    pub fn review_card_anchor(&self, scope: &str) -> Option<(String, f32)> {
        let line = self.selected_range().map(|(side, _, end)| LineRef::new(side, end));
        let row = self.review_comment_row(self.selected_path()?, line)?;
        let mut at = HEADER_H;
        let id = self.selected_comment()?;
        if let Some([_, y, _, h]) = ["review-note-", "line-comment-"].into_iter()
            .find_map(|prefix| memo::layout_in(scope, &format!("{prefix}{id}")))
            && let Some(viewport) = self.git.marker.get().map(|m| m.bounds.get())
            && viewport[3] > 0.
        {
            let top = y - viewport[1] - self.display().scroll_offset().unwrap_or_default();
            if top >= HEADER_H && top + h <= viewport[3] {
                return None;
            }
            if top >= HEADER_H {
                at = HEADER_H.max(viewport[3] - h);
            }
        }
        Some((row, at))
    }

    pub fn mark_review_view(&self, view: rune::El) -> rune::El {
        let marker = self.git.marker.get_or_init(|| {
            Rc::new(Marker {
                bounds: rune::Live::new([0.; 4]),
                row: std::cell::Cell::new(None),
                samples: std::cell::RefCell::new(std::array::from_fn(|_| Weak::new())),
            })
        });
        view.drawn_rect_into(&marker.bounds)
    }

    pub fn mark_review_row(&self, index: usize, row: rune::El, annotated: impl FnOnce() -> bool) -> rune::El {
        // A single thread can occupy the entire viewport between sparse markers.
        if !index.is_multiple_of(8) && !annotated() {
            return row;
        }
        let Some(marker) = self.git.marker.get().cloned() else {
            return row;
        };
        let rev = self.display().keys_rev();
        let sample = Rc::new(Sample { rev, index, rect: rune::Live::new([0.; 4]) });
        {
            let mut rows = marker.samples.borrow_mut();
            rows.rotate_right(1);
            rows[0] = Rc::downgrade(&sample);
        }
        // Unmounts run in reverse tree order, leaving the topmost visible
        // sample. Live rectangles track scroll without invalidating the view.
        row.drawn_rect_into(&sample.rect).on_unmount_any(move |tx| {
            let [_, top, _, height] = marker.bounds.get();
            let [_, y, _, h] = sample.rect.get();
            if h > 0. && y + h > top && y < top + height {
                marker.row.set(Some((rev, index, y - top)));
            }
            tx.live_only();
        })
    }

    pub fn resume_review_view(&self, scope: &str, tx: &mut rune::Tx) {
        let doc = self.display();
        let marker = self.git.marker.get().and_then(|m| m.row.take());
        let Some(y) = doc.scroll_offset().filter(|y| *y > 0.) else {
            return;
        };
        let scroll = format!("{scope}/scroll-scroll-area/scroll");
        if let Some((rev, index, at)) = marker
            && rev == doc.keys_rev()
            && doc.visible_rows().contains(&index)
            && let Some(row) = doc.row_meta(index)
        {
            tx.scroll_key_to(format!("{scroll}/rows/{}", key(doc, row)), at);
        } else {
            tx.scroll_to_instant(scroll, 0., y);
        }
    }
}
