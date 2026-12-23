//! Fork session workflow. Keep the provider's canonical diff, totals and tree independent
//! of the rows mounted by Rune Kit (packages/desktop/features/review/src/session/mod.rs).
mod position;
mod sidebar;
mod projection;
mod selection;
mod folds;
pub(crate) mod gesture;
pub use gesture::{Gap, press_gap};
pub use folds::CommentFold;

use crate::{ReviewHost, SessionReview, viewed::Viewed};
use opencode_code_view::{DiffDocState, ExpandMode};
use rune::Tx;
use rune_kit::diff::{LineRef, Side};
use std::collections::HashSet;

#[derive(Default)]
pub struct Workflow {
    pub branch_base: Option<String>,
    pub comparison_revision: Option<String>,
    pub branch_refs_revision: u64,
    pub(crate) viewed: Viewed,
    selection: selection::Selection,
    sidebar: sidebar::State,
    pub(crate) anchors: Option<Box<crate::context::Anchors>>,
    marker: std::cell::OnceCell<std::rc::Rc<position::Marker>>,
    pub(crate) reading: State,
    pub(crate) context_scan: std::cell::Cell<crate::file_text::ContextScan>,
}

#[derive(Default)]
pub(crate) enum State {
    #[default]
    Single,
    Continuous {
        key: u64,
        annotations: Option<u64>,
        filter: Filter,
        doc: Box<DiffDocState>,
        work: TextWork,
    },
}

pub(crate) enum Filter {
    All,
    Comments(Box<[folds::Fold]>),
}

/// Show-all streams one file per completion. Switching the projection cancels the cursor.
pub(crate) enum TextWork {
    Idle,
    ExpandFrom(usize),
    Reveal { file: usize, index: usize, all: bool },
}

pub struct Excerpt {
    pub path: String,
    pub anchor: Option<(Side, u32, u32)>,
    pub window: Option<(u32, String)>,
}

/// A plugin render supplies a complete desired document, scoped to a session generation.
pub enum Reading {
    Single,
    Annotations { key: u64, stamp: u64, anchor: Option<Box<position::Position>> },
    Continuous { key: u64, stamp: u64, filtered: bool, expanded: bool, order: Vec<String>, ranges: Vec<Excerpt>, only: Option<String>, anchor: Option<Box<position::Position>> },
}

struct Effects {
    retired: State,
    scroll: Option<Scroll>,
}

enum Scroll {
    Reveal(usize, Option<LineRef>),
    Restore(String, f32),
}

impl State {
    pub(crate) fn doc<'a>(&'a self, single: &'a DiffDocState) -> &'a DiffDocState {
        match self {
            Self::Single => single,
            Self::Continuous { doc, .. } => doc,
        }
    }

    fn dispose(self) {
        if let Self::Continuous { doc, .. } = self {
            opencode_code_view::prepared::drop_off_ui(doc.into_send_drop());
        }
    }
}

impl Workflow {
    pub fn continuous(&self) -> bool {
        matches!(self.reading, State::Continuous { .. })
    }
    pub fn filtered(&self) -> bool {
        matches!(self.reading, State::Continuous { filter: Filter::Comments(_), .. })
    }
    pub fn matches(&self, stamp: u64) -> bool {
        matches!(&self.reading, State::Continuous { key, .. } if *key == stamp)
    }
    pub fn annotation_stamp(&self) -> Option<u64> {
        match self.reading {
            State::Continuous { annotations, .. } => annotations,
            State::Single => None,
        }
    }
    pub(crate) fn next_text(&self) -> Option<usize> {
        let State::Continuous { work: TextWork::ExpandFrom(start), doc, .. } = &self.reading else { return None };
        (*start..doc.files().len()).find(|&i| {
            let f = &doc.files()[i];
            !f.binary && f.new_path.is_some() && !f.hunks.is_empty() && !doc.can_expand(i)
        })
    }

    pub(crate) fn advance(&mut self, file: usize) {
        if let State::Continuous { work, .. } = &mut self.reading {
            *work = TextWork::ExpandFrom(file + 1);
        }
    }

    pub fn release(&mut self) {
        self.anchors = None;
        std::mem::take(&mut self.reading).dispose();
    }
    pub(crate) fn reset_comparison(&mut self) {
        self.release();
        self.selection.clear();
        self.selection.cursor_side = Side::New;
        self.viewed = Viewed::default();
        self.sidebar = sidebar::State::Open;
        self.comparison_revision = None;
    }
    pub fn estimated_bytes(&self, seen: &mut HashSet<usize>) -> usize {
        self.viewed.bytes()
            + self.selection.bytes()
            + self.sidebar.bytes()
            + self.anchors.as_deref().map_or(0, crate::context::Anchors::retained_bytes)
            + self.marker.get().map_or(0, |_| std::mem::size_of::<position::Marker>())
            + self.branch_base.as_ref().map_or(0, String::capacity)
            + self.comparison_revision.as_ref().map_or(0, String::capacity)
            + match &self.reading {
                State::Single => 0,
                State::Continuous { doc, filter, .. } => {
                    let folds = match filter {
                        Filter::All => 0,
                        Filter::Comments(folds) => std::mem::size_of_val(&**folds) + folds.iter().map(folds::Fold::bytes).sum::<usize>(),
                    };
                    folds + std::mem::size_of::<DiffDocState>() + doc.estimated_bytes_dedup(seen)
                }
            }
    }
}

impl SessionReview {
    /// The filter and its keyboard selection follow the sidebar's file order
    /// (packages/desktop/plugins/review/panel.js), including comment-only files.
    pub fn filter_paths(&self) -> Vec<String> {
        match &self.git.reading {
            State::Single => self.meta.iter().map(|m| m.path.clone()).collect(),
            State::Continuous { doc, .. } => doc.files().iter().map(|f| f.path().to_owned()).collect(),
        }
    }

    pub fn display(&self) -> &DiffDocState {
        self.git.reading.doc(&self.diffs)
    }
    pub fn display_mut(&mut self) -> &mut DiffDocState {
        match &mut self.git.reading {
            State::Single => &mut self.diffs,
            State::Continuous { doc, .. } => doc,
        }
    }

    pub fn working_text(&self, path: &str) -> Option<&str> {
        [&self.diffs, self.display()]
            .into_iter()
            .find_map(|doc| doc.state.attached_text(doc.file_index(path)?).map(AsRef::as_ref))
    }

    pub(crate) fn review_landed(&mut self) {
        self.revalidate_patches();
        if self.payloads.is_full() {
            self.refresh_target();
        }
        if self.diffs.files().is_empty() {
            self.git.release();
        }
        self.stamp = self.stamp.wrapping_add(1);
    }

    pub fn reading_position(&self, scope: String) -> Option<Box<position::Position>> {
        position::Position::capture(self, scope)
    }

    pub fn set_reading(&mut self, event: Reading, tx: &mut Tx) {
        let Some(effects) = self.step(event) else { return };
        self.git.selection.reproject();
        effects.retired.dispose();
        tx.instant();
        match effects.scroll {
            Some(Scroll::Restore(key, y)) => tx.scroll_key_to(key, y),
            Some(Scroll::Reveal(file, Some(line))) => self.display_mut().state.scroll_to_line(file, line, tx),
            Some(Scroll::Reveal(file, None)) => self.display_mut().state.scroll_to_file(file, tx),
            None => (),
        }
    }

    fn step(&mut self, event: Reading) -> Option<Effects> {
        let mut scroll = None;
        let next = match event {
            Reading::Single => {
                let State::Continuous { doc, .. } = &self.git.reading else { return None };
                self.diffs.carry_find_from(doc);
                let file = self.active_path.as_deref().and_then(|path| self.diffs.file_index(path));
                self.diffs.show_only(file.or_else(|| (!self.diffs.files().is_empty()).then_some(0)));
                State::Single
            }
            Reading::Annotations { key, stamp, anchor } => {
                let State::Continuous { key: current, annotations, doc, .. } = &mut self.git.reading else { return None };
                if key != *current || annotations.replace(stamp).is_none_or(|old| old == stamp) {
                    return None;
                }
                let anchor = anchor?;
                let file = doc.file_index(anchor.path())?;
                let (key, y) = anchor.resolve(doc, file)?;
                return Some(Effects { retired: State::Single, scroll: Some(Scroll::Restore(key, y)) });
            }
            Reading::Continuous { key, stamp, filtered, expanded, order, ranges, only, anchor } => {
                // A width change only reflows the current document. Rebuilding the projection
                // would throw away expanded gaps and any text still loading for them.
                if self.git.matches(key) {
                    if let State::Continuous { annotations, .. } = &mut self.git.reading {
                        *annotations = Some(stamp);
                    }
                    let mode = self.diffs.mode();
                    let wrap = self.diffs.wrap();
                    let doc = self.display_mut();
                    let file = only.as_deref().and_then(|path| doc.file_index(path));
                    if doc.only() != file {
                        doc.show_only(file);
                        scroll = file.map(|i| Scroll::Reveal(i, None));
                        if let Some(path) = only {
                            self.active_path = Some(path);
                        }
                    } else if doc.mode() == mode && doc.wrap() == wrap { return None; }
                    let doc = self.display_mut();
                    doc.set_mode(mode);
                    doc.set_wrap(wrap);
                    if scroll.is_none() && let Some(anchor) = anchor
                        && let Some(file) = doc.file_index(anchor.path())
                        && let Some((key, y)) = anchor.resolve(doc, file)
                    {
                        scroll = Some(Scroll::Restore(key, y));
                    }
                    self.stamp = self.stamp.wrapping_add(1);
                    return Some(Effects { retired: State::Single, scroll });
                }
                let (mut doc, filter) = projection::document(&self.diffs, order, ranges, filtered, expanded);
                let only = only.as_deref().and_then(|path| doc.file_index(path));
                if only.is_some() { doc.show_only(only); }
                doc.set_mode(self.diffs.mode());
                doc.set_wrap(self.diffs.wrap());
                doc.set_expand_mode(if expanded { ExpandMode::Expand } else { ExpandMode::Collapse });
                let previous = self.display();
                doc.carry_find_from(previous);
                // A filtered reveal first lands in the canonical document. Transfer its
                // selection by path, since the visible file order can differ.
                if let Some(mut selection) = previous.selection()
                    && let Some(file) = previous.files().get(selection.file)
                    && let Some(index) = doc.file_index(file.path())
                    && [selection.start, selection.end].iter().all(|l| doc.row_of_line(index, l.side, l.line).is_some())
                {
                    selection.file = index;
                    doc.state.set_selection(Some(selection));
                }
                if self.git.continuous() {
                    let folded: HashSet<_> = previous
                        .files()
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| previous.collapsed(*i))
                        .map(|(_, f)| f.path())
                        .collect();
                    for i in 0..doc.files().len() {
                        if folded.contains(doc.files()[i].path()) {
                            doc.state.set_collapsed(i, true);
                        }
                    }
                }
                let selected = doc.selection().filter(|_| !self.git.continuous());
                let target = only.or_else(|| selected.map(|s| s.file))
                    .or_else(|| anchor.as_ref()?.file(previous, &doc))
                    .or_else(|| self.active_path.as_deref().and_then(|path| doc.file_index(path)))
                    .unwrap_or(0);
                if let Some(file) = doc.files().get(target) {
                    self.active_path = Some(file.path().to_owned());
                    let at = selected.filter(|s| s.file == target).map(|s| s.start);
                    scroll = Some(match anchor.filter(|_| at.is_none()).and_then(|a| a.resolve(&doc, target)) {
                        Some((key, y)) => Scroll::Restore(key, y),
                        None => Scroll::Reveal(target, at),
                    });
                }
                let work = if expanded { TextWork::ExpandFrom(0) } else { TextWork::Idle };
                State::Continuous { key, annotations: Some(stamp), filter, doc: Box::new(doc), work }
            }
        };
        let retired = std::mem::replace(&mut self.git.reading, next);
        self.revalidate_excerpts();
        self.stamp = self.stamp.wrapping_add(1);
        Some(Effects { retired, scroll })
    }

    /// Attached text can still contain a changed line removed by the comment filter.
    pub fn hidden_destination(&self, path: &str, at: Option<LineRef>) -> bool {
        if !self.git.filtered() {
            return false;
        }
        let Some(index) = self.display().file_index(path) else { return true };
        let Some(at) = at else { return false };
        !self.display().files()[index]
            .hunks
            .iter()
            .any(|h| h.lines.iter().any(|line| line.number(at.side) == Some(at.line)))
    }

    pub fn navigate(&mut self, path: &str, at: Option<LineRef>, tx: &mut Tx) -> bool {
        let Some(file) = self.display().file_index(path) else { return false };
        if let State::Continuous { annotations, .. } = &mut self.git.reading {
            // The next render belongs to this explicit reveal, not the old card.
            *annotations = None;
            self.active_path = Some(path.to_owned());
            self.tree.select(path);
            self.stamp += 1;
        } else {
            self.show(path);
        }
        self.tree.reveal(path, tx);
        let reveal_card = self.target_reveal().is_some() && self.selected_path() == Some(path);
        let doc = self.display_mut();
        if doc.only().is_some() && doc.only() != Some(file) {
            doc.show_only(Some(file));
        }
        if doc.collapsed(file) {
            doc.state.set_collapsed(file, false);
        }
        // The viewer resolves the actual row and card together. A line still
        // inside a gap needs Rune's expansion before that row can be keyed.
        if reveal_card && at.is_none_or(|line| doc.row_of_line(file, line.side, line.line).is_some()) {
            return true;
        }
        match at {
            Some(line) => doc.state.scroll_to_line(file, line, tx),
            None => doc.state.scroll_to_file(file, tx),
        }
        true
    }
}

pub fn focus_path(host: &mut dyn ReviewHost, sid: &str, path: &str, at: Option<LineRef>, tx: &mut Tx) -> bool {
    let Some(sr) = host.review().sessions.get(sid) else { return false };
    let hidden = sr.hidden_destination(path, at);
    if hidden {
        let Some(i) = sr.diffs.file_index(path) else { return false };
        if at.is_some_and(|line| sr.diffs.side_line(i, line.side, line.line).is_none())
            || !host.reveal_local_review(sid, path, true)
        {
            return false;
        }
    }
    let Some(sr) = host.review_mut().sessions.get_mut(sid) else { return false };
    // An oversized Single file comparison mounts only the requested path. A
    // different changed file can still be selected in the canonical document.
    if hidden || (sr.display().only().is_some() && sr.display().file_index(path).is_none()
        && sr.diffs.file_index(path).is_some()) {
        sr.git.release();
    }
    if !sr.navigate(path, at, tx) {
        return false;
    }
    crate::request_missing_file_texts(host, sid);
    true
}

pub(crate) fn focus_change(
    host: &mut dyn ReviewHost,
    sid: &str,
    path: &str,
    anchor: Option<&crate::Anchor>,
    tx: &mut Tx,
) -> bool {
    let Some(sr) = host.review().sessions.get(sid) else { return false };
    let Some(i) = sr.diffs.file_index(path) else { return false };
    let found = anchor.and_then(|a| crate::focus::locate(&sr.diffs.files()[i], a));
    if !focus_path(host, sid, path, found.map(|a| LineRef::new(a.side, a.top)), tx) {
        return false;
    }
    if let Some(at) = found
        && let Some(sr) = host.review_mut().sessions.get_mut(sid)
        && let Some(file) = sr.display().file_index(path)
    {
        let start = LineRef::new(at.side, at.start);
        let end = LineRef::new(at.side, at.end);
        sr.display_mut().state.set_selection(Some(rune_kit::diff::LineRange { file, start, end }));
    }
    tx.instant();
    true
}
