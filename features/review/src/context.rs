//! Side-specific, bounded context for the continuous review document. A slot wakes the
//! review poll on completion; pending requests never supersede one another.
use crate::{ChangeMode, ReviewHost};
use opencode_kit::client::Server;
use rune::{Latest, Waker};
use rune_kit::diff::Side;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    sync::Arc,
};

const MAX_FILE: usize = 2 * 1024 * 1024;
const MAX_WINDOW: usize = 128 * 1024;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const WORKERS: usize = 3;

#[derive(Debug)]
pub struct Window {
    /// Physical coordinates, inclusive and one-based. text begins at first.
    pub first: u32,
    pub start: u32,
    pub end: u32,
    pub total: u32,
    pub text: String,
}

#[derive(Clone, Debug)]
pub enum Status {
    Pending,
    NoSource(&'static str),
    Unavailable(&'static str),
    Ready(Arc<Window>),
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Document {
    server: String,
    directory: String,
    session: String,
    mode: ChangeMode,
    generation: u64,
    revision: u64,
}

impl Document {
    fn current(host: &dyn ReviewHost, sid: &str) -> Option<Self> {
        let sr = host.review().sessions.get(sid)?;
        Some(Self {
            server: host.live_server().map(|s| s.base.clone()).unwrap_or_default(),
            directory: host.session_directory(sid)?.into(),
            session: sid.into(),
            mode: sr.mode,
            generation: sr.document_generation(),
            revision: sr.load.loaded_revision()?.1,
        })
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Interval {
    path: String,
    side: Side,
    start: u32,
    end: u32,
    padding: u32,
    excerpt: Option<String>,
    source_version: Option<String>,
}

impl Interval {
    fn bytes(&self) -> usize {
        self.path.capacity()
            + self.excerpt.as_ref().map_or(0, String::capacity)
            + self.source_version.as_ref().map_or(0, String::capacity)
    }
}

struct Pending {
    document: Document,
    interval: Interval,
    explicit: bool,
}

#[derive(Default)]
struct Lane {
    job: Option<Pending>,
    work: Latest<Status>,
}

#[derive(Default)]
struct Reads {
    document: Option<Document>,
    cache: HashMap<Interval, Status>,
    bytes: usize,
    // Interactive reads must still complete after the retained discussion budget is full.
    recent: VecDeque<(Interval, Status)>,
    lanes: [Lane; WORKERS],
}

#[derive(Default)]
pub(crate) struct Reader(RefCell<Reads>);

impl Reader {
    pub(crate) fn refreshes(&self, sid: &str, revision: u64) -> bool {
        self.0.borrow().document.as_ref().is_some_and(|doc| doc.session == sid && doc.revision != revision)
    }

    pub(crate) fn set_waker(&self, waker: Waker) {
        for lane in &self.0.borrow().lanes {
            lane.work.set_waker(waker.clone());
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        let reads = self.0.borrow();
        reads.bytes
            + reads
                .recent
                .iter()
                .map(|(key, value)| {
                    key.bytes()
                        + match value {
                            Status::Ready(w) => w.text.capacity(),
                            _ => 0,
                        }
                })
                .sum::<usize>()
            + reads.cache.capacity() * std::mem::size_of::<(Interval, Status)>()
            + reads.lanes.iter().filter_map(|l| l.job.as_ref()).map(|j| j.interval.bytes()).sum::<usize>()
    }

    pub(crate) fn cold(&self, ctx: crate::ReviewSweepContext, mode: crate::ReviewSweepMode) -> bool {
        self.0.borrow().document.as_ref().is_some_and(|d| {
            mode.releases_active()
                || (ctx.active_session != Some(d.session.as_str())
                    && !ctx.visible_sessions.contains(&d.session.as_str()))
        })
    }

    pub(crate) fn clear(&self) {
        let mut reads = self.0.borrow_mut();
        for lane in &mut reads.lanes {
            lane.work.cancel();
            lane.job = None;
        }
        reads.recent.clear();
        reads.recent.shrink_to_fit();
        reads.cache.clear();
        reads.cache.shrink_to_fit();
        reads.document = None;
        reads.bytes = 0;
    }
}

enum Source {
    Captured(Arc<String>),
    LocalWorking(String),
    #[cfg(not(target_arch = "wasm32"))]
    Blob {
        directory: String,
        revision: String,
    },
    RemoteWorking(Server, String),
}

impl Source {
    fn text(self, path: &str) -> Option<Arc<String>> {
        match self {
            Self::Captured(text) => Some(text),
            Self::LocalWorking(dir) => crate::file_text::local_text(&dir, path).map(Arc::new),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Blob { directory, revision } => {
                let root = crate::branch::checkout_root(std::path::Path::new(&directory))?;
                let obj = format!("{revision}:{path}");
                let args = ["cat-file", "blob", &obj];
                let bytes = crate::branch::git::run_limited(&root, None, &args, MAX_FILE).ok()?;
                if bytes.contains(&0) {
                    return None;
                }
                String::from_utf8(bytes).ok().map(Arc::new)
            }
            Self::RemoteWorking(server, dir) => {
                let path = crate::data::encode_fs_path(path);
                let dir = crate::data::encode_uri_component(&dir);
                let bytes = server
                    .get_bytes_with_limit(
                        &format!("/api/fs/read/{path}?location%5Bdirectory%5D={dir}"),
                        MAX_FILE as u64,
                    )
                    .ok()?;
                if bytes.contains(&0) {
                    return None;
                }
                String::from_utf8(bytes).ok().map(Arc::new)
            }
        }
    }
}

fn source(host: &dyn ReviewHost, doc: &Document, req: &Interval) -> Option<Source> {
    let sr = host.review().sessions.get(&doc.session)?;
    let file = sr.diffs.files().iter().find(|f| match req.side {
        Side::Old => f.old_path.as_deref() == Some(&req.path),
        Side::New => f.new_path.as_deref() == Some(&req.path),
    });
    if let Some(text) = file.and_then(|f| f.text(req.side)).filter(|t| t.len() <= MAX_FILE) {
        return Some(Source::Captured(Arc::new(text.to_owned())));
    }
    if doc.mode == ChangeMode::Turn || host.live_server().is_none() {
        let text = match req.side {
            Side::New => sr.working_text(&req.path).map(|s| Arc::new(s.to_owned())),
            Side::Old => None,
        }?;
        return (text.len() <= MAX_FILE).then_some(Source::Captured(text));
    }
    if host.local_branch_review(&doc.session) {
        if req.side == Side::New {
            return Some(Source::LocalWorking(doc.directory.clone()));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let revision = match doc.mode {
                ChangeMode::Git | ChangeMode::Branch => sr.git.comparison_revision.as_deref()?,
                ChangeMode::Turn => return None,
            };
            return Some(Source::Blob { directory: doc.directory.clone(), revision: revision.to_owned() });
        }
    }
    if req.side == Side::New {
        return Some(Source::RemoteWorking(host.live_server()?.clone(), doc.directory.clone()));
    }
    None
}

fn content_version(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{:x}", Sha256::digest(text))
}

/// Fingerprint a complete source supplied by the selecting view, within the reader's budget.
pub fn selected_source_version(text: &str) -> Option<String> {
    (text.len() <= MAX_FILE).then(|| content_version(text))
}

/// Record evidence available at comment creation without starting a file read on the UI thread.
pub fn anchor_version(host: &dyn ReviewHost, sid: &str, path: &str, side: Side) -> Option<String> {
    let sr = host.review().sessions.get(sid)?;
    if side == Side::Old
        && sr.mode != ChangeMode::Turn
        && host.local_branch_review(sid)
        && let Some(rev) = &sr.git.comparison_revision
    {
        return Some(format!("git:{rev}"));
    }
    let file = sr.diffs.files().iter().find(|f| match side {
        Side::New => f.new_path.as_deref() == Some(path),
        Side::Old => f.old_path.as_deref() == Some(path),
    });
    let text = file.and_then(|f| f.text(side)).or_else(|| (side == Side::New).then(|| sr.working_text(path)).flatten());
    if let Some(text) = text {
        return selected_source_version(text);
    }
    None
}

fn locate(text: &str, req: &Interval, original_revision: bool) -> Status {
    let mut start = req.start;
    if let Some(excerpt) = &req.excerpt {
        if excerpt.trim().is_empty() {
            return Status::Unavailable("No saved source excerpt");
        }
        let mut saved = excerpt.split('\n');
        let Some(first) = saved.next() else {
            return Status::Unavailable("No saved source excerpt");
        };
        let original = original_revision
            || req
                .source_version
                .as_deref()
                .is_some_and(|version| version.starts_with("sha256:") && content_version(text) == version);
        let exact = original
            && text
                .lines()
                .skip(req.start as usize - 1)
                .take((req.end - req.start + 1) as usize)
                .eq(excerpt.split('\n'));
        if !exact {
            let mut found = None;
            let mut iter = text.lines().enumerate();
            while let Some((i, line)) = iter.next() {
                if line == first && iter.clone().map(|(_, l)| l).take(saved.clone().count()).eq(saved.clone()) {
                    if found.is_some() {
                        return Status::Unavailable("Source excerpt occurs more than once");
                    }
                    found = Some(i as u32 + 1);
                }
            }
            let Some(at) = found else {
                return Status::Unavailable("Source excerpt has changed");
            };
            start = at;
        }
    }
    let end = start.saturating_add(req.end - req.start);
    let total = text.lines().count() as u32;
    if end > total {
        return Status::Unavailable("Range outside the comparison source");
    }
    let first = start.saturating_sub(req.padding).max(1);
    let last = end.saturating_add(req.padding).min(total);
    let mut window = String::new();
    for (i, line) in text.lines().skip(first as usize - 1).take((last - first + 1) as usize).enumerate() {
        if window.len() + line.len() + 1 > MAX_WINDOW {
            return Status::Unavailable("Source window exceeds the context budget");
        }
        if i > 0 {
            window.push('\n');
        }
        window.push_str(line);
    }
    Status::Ready(Arc::new(Window { first, start, end, total, text: window }))
}

/// Read the comparison side at an inclusive interval. With content evidence the selected
/// interval follows a unique match. With no evidence callers request physical coordinates.
#[allow(clippy::too_many_arguments)]
pub fn read_anchor(
    host: &dyn ReviewHost,
    sid: &str,
    path: &str,
    side: Side,
    start: u32,
    end: u32,
    excerpt: Option<&str>,
    padding: u32,
    source_version: Option<&str>,
) -> Status {
    read_interval(host, sid, path, side, start, end, excerpt, padding, ReadKind::Anchor, source_version)
}

#[allow(clippy::too_many_arguments)]
pub fn read(
    host: &dyn ReviewHost,
    sid: &str,
    path: &str,
    side: Side,
    start: u32,
    end: u32,
    excerpt: Option<&str>,
    padding: u32,
) -> Status {
    read_interval(host, sid, path, side, start, end, excerpt, padding, ReadKind::Explicit, None)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadKind {
    Anchor,
    Explicit,
}

#[allow(clippy::too_many_arguments)]
fn read_interval(
    host: &dyn ReviewHost,
    sid: &str,
    path: &str,
    side: Side,
    start: u32,
    end: u32,
    excerpt: Option<&str>,
    padding: u32,
    kind: ReadKind,
    source_version: Option<&str>,
) -> Status {
    let explicit = kind != ReadKind::Anchor;
    // Gestures address the displayed file. Its historical side can have a different name.
    let path = if explicit {
        host.review()
            .sessions
            .get(sid)
            .and_then(|sr| sr.diffs.file_index(path).and_then(|i| sr.diffs.files().get(i)))
            .map(|f| match side {
                Side::Old => f.old_path.as_deref(),
                Side::New => f.new_path.as_deref(),
            })
            .unwrap_or(Some(path))
    } else {
        Some(path)
    };
    let Some(path) = path else {
        return Status::NoSource("Source unavailable for this comparison side");
    };
    if path.is_empty()
        || path.len() > 4096
        || path.contains(['\\', ':', '\0'])
        || path.split('/').any(|p| matches!(p, "" | "." | ".."))
        || start == 0
        || end < start
        || end - start >= 512
        || padding > 128
        || excerpt.is_some_and(|s| s.len() > 16 * 1024 || s.split('\n').count() != (end - start + 1) as usize)
    {
        return Status::Unavailable("Invalid comparison range");
    }
    let Some(doc) = Document::current(host, sid) else {
        return Status::Unavailable("Comparison unavailable");
    };
    let reader = &host.review().contexts;
    let req = Interval {
        path: path.into(),
        side,
        start,
        end,
        padding,
        excerpt: excerpt.map(str::to_owned),
        source_version: source_version.filter(|v| v.len() <= 72).map(str::to_owned),
    };
    if reader.0.borrow().document.as_ref() != Some(&doc) {
        reader.clear();
        reader.0.borrow_mut().document = Some(doc.clone());
    }
    let mut reads = reader.0.borrow_mut();
    if let Some(state) = reads.cache.get(&req) {
        return state.clone();
    }
    if explicit && let Some(index) = reads.recent.iter().position(|(k, _)| k == &req) {
        let status = reads.recent[index].1.clone();
        return status;
    }
    if reads.lanes.iter().any(|lane| lane.job.as_ref().is_some_and(|j| j.interval == req)) {
        return Status::Pending;
    }
    if !explicit
        && (reads.cache.len() >= MAX_ENTRIES || reads.bytes.saturating_add(req.bytes() + MAX_WINDOW + 1) > MAX_BYTES)
    {
        return Status::Unavailable("Comparison context budget reached");
    }
    let allowed = if explicit { WORKERS } else { WORKERS - 1 };
    let Some(lane) = reads.lanes[..allowed].iter_mut().rev().find(|lane| lane.job.is_none()) else {
        return Status::Pending;
    };
    let Some(source) = source(host, &doc, &req) else {
        return Status::NoSource("Source unavailable for this comparison side");
    };
    let original_revision = side == Side::Old
        && doc.mode != ChangeMode::Turn
        && source_version.and_then(|v| v.strip_prefix("git:")).is_some_and(|version| {
            host.review().sessions.get(sid).and_then(|sr| sr.git.comparison_revision.as_deref()) == Some(version)
        });
    lane.job = Some(Pending { document: doc, interval: req.clone(), explicit });
    lane.work.request(req, move |req| match source.text(&req.path) {
        Some(text) => locate(&text, &req, original_revision),
        None => Status::NoSource("Comparison source could not be read"),
    });
    Status::Pending
}

/// A refresh can temporarily leave a verified comment-only row outside the display projection.
pub fn loading(host: &dyn ReviewHost, sid: &str) -> bool {
    host.review()
        .contexts
        .0
        .borrow()
        .lanes
        .iter()
        .any(|lane| lane.job.as_ref().is_some_and(|job| job.document.session == sid))
}

pub(crate) fn poll(host: &mut dyn ReviewHost) -> bool {
    let reader = &host.review().contexts;
    let mut reads = reader.0.borrow_mut();
    let mut changed = None;
    for i in 0..reads.lanes.len() {
        let lane = &mut reads.lanes[i];
        let Some(result) = lane.work.take() else {
            continue;
        };
        let Some(job) = lane.job.take() else { continue };
        if Document::current(host, &job.document.session).as_ref() != Some(&job.document) {
            continue;
        }
        let bytes = job.interval.bytes()
            + match &result {
                Status::Ready(w) => w.text.capacity(),
                _ => 0,
            };
        if job.explicit {
            // Eight results are bounded by the per-window and per-key limits. Consumers retain
            // the text they accept; old explicit reads can be fetched again after eviction.
            if reads.recent.len() == 8 {
                reads.recent.pop_front();
            }
            reads.recent.push_back((job.interval, result));
        } else if reads.bytes.saturating_add(bytes) <= MAX_BYTES && reads.cache.len() < MAX_ENTRIES {
            reads.bytes += bytes;
            reads.cache.insert(job.interval, result);
        }
        changed = Some(job.document.session);
    }
    drop(reads);
    if let Some(sid) = changed {
        if let Some(sr) = host.review_mut().sessions.get_mut(&sid) {
            sr.stamp += 1;
        }
        host.on_review_changed(&sid);
        return true;
    }
    false
}
