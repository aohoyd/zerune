//! Folded and expanded context use the checkout and comparison that requested the text.
use crate::{ChangeMode, ReviewHost};
use opencode_code_view::{DiffDocState, ExpandMode};
use rune_kit::diff::FileStatus;

// A patch gives the first gap's length, but only whole-file context tells Rune
// where the last gap ends (packages/desktop/crates/opencode-code-view/src/data/review.rs).
// Visit each visible file once, including failed reads and files evicted by the
// text budget. Never cycle through evictions while the viewport is stationary.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Viewport {
    generation: u64,
    projection: usize,
    first: usize,
    last: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) enum ContextScan {
    #[default]
    Idle,
    Scanning { view: Viewport, next: usize },
    Done { view: Viewport, rows: u64 },
}

impl ContextScan {
    fn step(&mut self, view: Viewport, doc: &DiffDocState) -> Option<usize> {
        let start = match *self {
            Self::Scanning { view: prev, next } if prev == view => next,
            _ => view.first,
        };
        let file = (start..=view.last).find(|&i| {
            let f = &doc.files()[i];
            !doc.collapsed(i)
                && !f.binary
                && !f.hunks.is_empty()
                && !matches!(f.status, FileStatus::Added | FileStatus::Deleted)
                && !doc.can_expand(i)
                && doc.hidden(i, f.hunks.len()).is_none()
        });
        // Record the row revision only after the last reply has rebuilt the gaps.
        // Reopening a folded file or reclaiming its text can then restart the scan.
        *self = match file {
            Some(i) => Self::Scanning { view, next: i + 1 },
            None => Self::Done { view, rows: doc.keys_rev() },
        };
        file
    }
}

pub(crate) fn load_visible_context(host: &mut dyn ReviewHost) {
    let Some(sid) = host.active_session_id() else { return };
    let review = host.review();
    let Some(sr) = review.sessions.get(sid) else { return };
    let doc = sr.display();
    if doc.expand_mode() != ExpandMode::Collapse || !sr.load.ready() || doc.files().is_empty() {
        return;
    }
    let (first, last) = if let Some(i) = doc.only() {
        (i, i)
    } else {
        let mut rows = doc.visible_rows();
        let Some(first) = rows.next().and_then(|i| doc.row_meta(i)) else { return };
        let last = rows.next_back().and_then(|i| doc.row_meta(i)).unwrap_or(first);
        (first.file, last.file)
    };
    let view = Viewport { generation: sr.generation, projection: doc.files_ptr(), first, last };
    let mut scan = sr.git.context_scan.get();
    if matches!(scan, ContextScan::Done { view: prev, rows } if prev == view && rows == doc.keys_rev()) {
        return;
    }
    // Keep historical snapshots independent of the current working tree. Explicit
    // reveals and Show all have priority on the shared file reader.
    if sr.mode == ChangeMode::Turn
        || (sr.mode == ChangeMode::Branch && !host.local_branch_review(sid))
        || review.file_fetch.is_busy()
        || host.live_server().is_none()
        || host.session_directory(sid).is_none_or(str::is_empty)
        || !host.review_surface_visible()
    {
        return;
    }
    let file = scan.step(view, doc);
    sr.git.context_scan.set(scan);
    if let Some(file) = file {
        crate::request_file_text(host, file);
    }
}

pub(crate) fn local_text(directory: &str, path: &str) -> Option<String> {
    use std::{
        fs,
        io::Read,
        path::{Component, Path},
    };
    const TEXT_BYTES: usize = 2 * 1024 * 1024;
    let root = crate::branch::checkout_root(Path::new(directory))?;
    let relative = Path::new(path);
    if relative.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let file = root.join(relative);
    let parent = file.parent()?.canonicalize().ok()?;
    if !parent.starts_with(&root) {
        return None;
    }
    let meta = fs::symlink_metadata(&file).ok()?;
    if meta.is_symlink() {
        return fs::read_link(file).ok()?.to_str().map(str::to_owned);
    }
    if !meta.is_file() || meta.len() > TEXT_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(file).ok()?.take((TEXT_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
    if bytes.len() > TEXT_BYTES || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Continue a visible Show-all request through the existing single worker slot.
pub fn advance(host: &mut dyn ReviewHost) {
    if host.review().file_fetch.is_pending() {
        return;
    }
    let Some(sid) = host.active_session_id() else { return };
    let Some(sr) = host.review().sessions.get(sid) else { return };
    let Some(file) = sr.git.next_text() else { return };
    if host.live_server().is_none() || !host.review_surface_visible() {
        return;
    }
    crate::request_file_text(host, file);
}
