//! A single omitted interval may cross several Git hunks. Reserve a slot for
//! each patch fragment and one empty hunk covering the entire hidden interval.
//! Rune only sees the context gaps we have actually revealed.
use super::{Filter, SessionReview, State, projection::section};
use rune_kit::diff::{DiffMode, DiffRowKind, DiffRowMeta, EXPAND_STEP, Hunk, Side, SplitRow};

pub(super) struct Patch {
    pub source: usize,
    pub start: usize,
    pub count: usize,
    pub pairs: usize,
}

type Position = [u32; 2];

fn first(h: &Hunk) -> Position {
    [h.first(Side::Old), h.first(Side::New)]
}

fn end(h: &Hunk) -> Position {
    let [a, b] = first(h);
    [a.saturating_add(h.old_count), b.saturating_add(h.new_count)]
}

fn advance(pos: Position, n: u32) -> Position {
    pos.map(|v| v.saturating_add(n))
}

fn span(empty: &Hunk, from: Position, to: Position) -> Hunk {
    let mut h = empty.clone();
    h.old_count = to[0].saturating_sub(from[0]);
    h.new_count = to[1].saturating_sub(from[1]);
    h.old_start = from[0].saturating_sub(u32::from(h.old_count == 0));
    h.new_start = from[1].saturating_sub(u32::from(h.new_count == 0));
    h
}

struct Fragment {
    patch: Patch,
    at: Position,
    offset: usize,
}

pub(crate) struct Fold {
    file: usize,
    slot: usize,
    patches: Box<[Fragment]>,
    total: usize,
    from: Position,
    to: Position,
    direction: Direction,
    state: Visibility,
}

#[derive(Clone, Copy)]
enum Direction {
    Up,
    Down,
}

#[derive(Clone, Copy)]
enum Visibility {
    Hidden { rows: usize, pairs: usize },
    Open,
}

impl Fold {
    pub(super) fn group(file: usize, hunks: &mut Vec<Hunk>, patches: Vec<Patch>, folds: &mut Vec<Self>) {
        if patches.is_empty() {
            return;
        }
        let mut sources = patches.into_iter();
        let mut input = std::mem::take(hunks).into_iter().peekable();
        while let Some(h) = input.next() {
            if !h.lines.is_empty() {
                hunks.push(h);
                continue;
            }
            let slot = hunks.len();
            let from = hunks.last().map_or([1, 1], end);
            let mut cursor = from;
            let mut rows = 0;
            let mut pairs = 0;
            let mut parts = Vec::new();
            for hidden in std::iter::once(h.clone()).chain(std::iter::from_fn(|| input.next_if(|h| h.lines.is_empty())))
            {
                let patch = sources.next().expect("each omitted patch has a source");
                rows += first(&hidden)[0].saturating_sub(cursor[0]) as usize;
                let offset = rows;
                rows += patch.count;
                pairs += patch.pairs;
                parts.push(Fragment { patch, at: first(&hidden), offset });
                cursor = end(&hidden);
            }
            let to = input.peek().map_or(cursor, first);
            rows += to[0].saturating_sub(cursor[0]) as usize;
            let direction = if slot == 0 && input.peek().is_some() { Direction::Up } else { Direction::Down };
            let fold = Self {
                file,
                slot,
                patches: parts.into_boxed_slice(),
                total: rows,
                from,
                to,
                direction,
                state: Visibility::Hidden { rows, pairs },
            };
            for i in slot..=fold.last() {
                let start = if i <= fold.marker() { from } else { to };
                let stop = if i < fold.marker() { from } else { to };
                hunks.push(span(&h, start, stop));
            }
            folds.push(fold);
        }
    }

    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.patches)
    }

    fn last(&self) -> usize {
        self.slot + self.patches.len()
    }

    fn marker(&self) -> usize {
        match self.direction {
            Direction::Up => self.slot,
            Direction::Down => self.last(),
        }
    }

    fn hidden(&self, mode: DiffMode) -> usize {
        match self.state {
            Visibility::Open => 0,
            Visibility::Hidden { rows, pairs } => rows + if mode == DiffMode::Unified { pairs } else { 0 },
        }
    }

    // A replacement occupies one split row or two unified lines. Inspect
    // only the candidate step and stop before a pair that won't fit.
    fn step(&self, source: &[Hunk], mode: DiffMode, all: bool, tail: u32) -> Option<Step> {
        let Visibility::Hidden { rows, pairs } = self.state else { return None };
        const N: usize = EXPAND_STEP as usize;
        let up = matches!(self.direction, Direction::Up);
        let total = self.total + tail as usize;
        let remaining = rows + tail as usize;
        let start = if up { remaining } else { total - remaining };
        let open = all || self.hidden(mode) + tail as usize <= N;
        let (shown, next) = if open {
            (remaining, Visibility::Open)
        } else {
            let limit = remaining.min(N);
            let lo = if up { start - limit } else { start };
            let mut pair = [false; N];
            for frag in &self.patches {
                let p = &frag.patch;
                let a = frag.offset.max(lo);
                let b = (frag.offset + p.count).min(lo + limit);
                if a >= b || p.pairs == 0 {
                    continue;
                }
                let h = source.get(p.source)?;
                let rows = h.split_rows().skip(p.start + (a - frag.offset)).take(b - a);
                for (i, row) in rows.enumerate() {
                    pair[a - lo + i] = matches!(row, SplitRow::Pair { .. });
                }
            }
            let mut budget = N;
            let mut paired = pairs;
            let mut shown = 0;
            for i in 0..limit {
                let is_pair = pair[if up { limit - 1 - i } else { i }];
                let width = 1 + usize::from(is_pair && mode == DiffMode::Unified);
                if budget < width {
                    break;
                }
                budget -= width;
                paired -= usize::from(is_pair);
                shown += 1;
            }
            (shown, Visibility::Hidden { rows: remaining - shown, pairs: paired })
        };
        let cut = if up { start - shown } else { start + shown };
        let (lo, hi) = (start.min(cut), start.max(cut));
        let patch_rows = self
            .patches
            .iter()
            .map(|f| (f.offset + f.patch.count).min(hi).saturating_sub(f.offset.max(lo)))
            .sum::<usize>();
        let needs_text = patch_rows < shown;
        Some(Step { cut, next, needs_text })
    }

    fn sections(&self, source: &[Hunk], empty: &Hunk, cut: usize, tail: u32) -> Option<Vec<Hunk>> {
        let up = matches!(self.direction, Direction::Up);
        let to = advance(self.to, tail);
        let mut parts = Vec::with_capacity(self.patches.len() + 1);
        let mut edge = advance(self.from, cut as u32);
        for frag in &self.patches {
            let p = &frag.patch;
            let h = source.get(p.source)?;
            let prefix = cut.saturating_sub(frag.offset).min(p.count);
            if !up && prefix == 0 {
                parts.push(span(empty, edge, edge));
                continue;
            }
            let mut cursor = frag.at;
            let mut iter = h.split_rows().skip(p.start).take(p.count);
            let top = section(h, empty, &mut cursor, iter.by_ref().take(prefix), !up);
            if cut >= frag.offset {
                edge = advance(cursor, (cut - frag.offset - prefix) as u32);
            }
            parts.push(if up { section(h, empty, &mut cursor, iter, true) } else { top });
        }
        for part in &mut parts {
            if part.lines.is_empty() {
                *part = span(empty, edge, edge);
            }
        }
        let (lo, hi) = if up { (self.from, edge) } else { (edge, to) };
        parts.insert(self.marker() - self.slot, span(empty, lo, hi));
        Some(parts)
    }
}

struct Step {
    cut: usize,
    next: Visibility,
    needs_text: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CommentFold {
    pub index: usize,
    pub hidden: u32,
}

fn boundary(hunks: &[Hunk], row: DiffRowMeta) -> usize {
    match row.kind {
        DiffRowKind::FileHeader | DiffRowKind::FileNote => 0,
        DiffRowKind::Gap(i) => i,
        DiffRowKind::Line => {
            let (side, n) = match row.new_line {
                Some(n) => (Side::New, n),
                None => (Side::Old, row.old_line.unwrap_or_default()),
            };
            let i = hunks.partition_point(|h| h.end_u64(side) <= u64::from(n));
            i + usize::from(hunks.get(i).is_some_and(|h| h.first(side) <= n))
        }
    }
}

impl SessionReview {
    pub fn comment_fold(&self, row: DiffRowMeta, after: bool) -> Option<CommentFold> {
        let State::Continuous { filter: Filter::Comments(folds), doc, .. } = &self.git.reading else { return None };
        if folds.is_empty() || doc.collapsed(row.file) {
            return None;
        }
        let hunks = &doc.files()[row.file].hunks;
        let (start, stop) = if after {
            if doc.row_meta(row.index + 1).is_some_and(|r| r.file == row.file) {
                return None;
            }
            (boundary(hunks, row), hunks.len())
        } else {
            let prior = row.index.checked_sub(1).and_then(|i| doc.row_meta(i)).filter(|r| r.file == row.file);
            (prior.map_or(0, |r| boundary(hunks, r)), boundary(hunks, row))
        };
        if start >= stop {
            return None;
        }
        let index = folds.partition_point(|f| (f.file, f.marker()) < (row.file, start));
        let f = folds.get(index)?;
        if f.file != row.file || f.marker() >= stop {
            return None;
        }
        let hidden = f.hidden(doc.mode());
        if hidden == 0 {
            return None;
        }
        // A patch-only file can acquire a tail when its text arrives.
        let tail = if f.last() + 1 == hunks.len() { doc.hidden(row.file, hunks.len()).unwrap_or(0) } else { 0 };
        Some(CommentFold { index, hidden: (hidden as u32).saturating_add(tail) })
    }

    pub(super) fn reveal_comment(&mut self, file: usize, index: usize, all: bool) -> bool {
        let State::Continuous { doc, filter: Filter::Comments(folds), .. } = &mut self.git.reading else {
            return false;
        };
        let Some(fold) = folds.get_mut(index).filter(|f| f.file == file) else { return false };
        let shown = &doc.files()[file];
        let Some(source) = self.diffs.files().iter().find(|f| f.path() == shown.path()) else { return false };
        let last = fold.last() + 1;
        let tail = if last == shown.hunks.len() { doc.hidden(file, last).unwrap_or(0) } else { 0 };
        let Some(reveal) = fold.step(&source.hunks, doc.mode(), all, tail) else { return false };
        if reveal.needs_text && !doc.can_expand(file) {
            return true;
        }
        let Some(parts) = fold.sections(&source.hunks, &shown.hunks[fold.marker()], reveal.cut, tail) else {
            return false;
        };
        fold.to = advance(fold.to, tail);
        fold.total += tail as usize;
        fold.state = reveal.next;
        doc.replace_review_hunks(file, fold.slot, parts);
        self.stamp = self.stamp.wrapping_add(1);
        false
    }
}
