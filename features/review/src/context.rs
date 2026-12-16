//! Side-specific, bounded context for the continuous review document. A slot wakes the
//! review poll on completion; pending requests never supersede one another.
use crate::{ChangeMode, ReviewHost};
use opencode_code_view::notes::location::{Location, locate};
use opencode_kit::client::Server;
use rune::{Latest, Waker};
use rune_kit::diff::Side;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    sync::{Arc, OnceLock},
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
    /// Full-side fingerprint for a gutter selection after the source itself was evicted.
    pub version: Arc<str>,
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
    kind: ReadKind,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Reading(Box<Pending>),
}

enum Event {
    Start(Box<Pending>),
    Finished,
    Cancel,
}

fn step(state: &mut State, event: Event) -> Option<Box<Pending>> {
    match event {
        Event::Start(job) => *state = State::Reading(job),
        Event::Cancel => *state = State::Idle,
        Event::Finished => {
            if let State::Reading(job) = std::mem::take(state) {
                return Some(job);
            }
        }
    }
    None
}

#[derive(Default)]
struct Lane {
    state: State,
    work: Latest<Status>,
}

// The two background readers can be asked for many excerpts in one file.
// Share the complete side and its fingerprint only within this document revision.
struct Shared {
    path: String,
    side: Side,
    text: OnceLock<Option<Arc<String>>>,
    version: OnceLock<Arc<str>>,
}

impl Shared {
    fn bytes(&self) -> usize {
        self.path.capacity()
            + self.text.get().and_then(Option::as_ref).map_or(0, |s| s.capacity())
            + self.version.get().map_or(0, |v| v.len())
    }
}

#[derive(Default)]
struct Reads {
    document: Option<Document>,
    cache: HashMap<Interval, Status>,
    bytes: usize,
    // Interactive reads must still complete after the retained discussion budget is full.
    recent: VecDeque<(Interval, Status)>,
    lanes: [Lane; WORKERS],
    sources: VecDeque<Arc<Shared>>,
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
                            Status::Ready(w) => w.text.capacity() + w.version.len(),
                            _ => 0,
                        }
                })
                .sum::<usize>()
            + reads.cache.capacity() * std::mem::size_of::<(Interval, Status)>()
            + reads.sources.iter().map(|s| s.bytes()).sum::<usize>()
            + reads.lanes.iter().map(|lane| match &lane.state {
                State::Idle => 0,
                State::Reading(job) => job.interval.bytes() + std::mem::size_of::<Pending>(),
            }).sum::<usize>()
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
            step(&mut lane.state, Event::Cancel);
        }
        reads.sources.clear();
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
    WithFallback(Box<Source>, Arc<String>),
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
            Self::WithFallback(primary, loaded) => primary.text(path).or(Some(loaded)),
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

/// Worker reads for an anchor created before any comparison document is loaded.
pub fn remote_text(server: Server, directory: String, path: &str) -> Option<Arc<String>> {
    Source::RemoteWorking(server, directory).text(path)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn revision_text(directory: String, revision: String, path: &str) -> Option<Arc<String>> {
    if !matches!(revision.len(), 40 | 64) || !revision.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Source::Blob { directory, revision }.text(path)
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
    let server = host.live_server();
    if req.side == Side::Old {
        #[cfg(not(target_arch = "wasm32"))]
        if doc.mode != ChangeMode::Turn && server.is_some() && host.local_branch_review(&doc.session) {
            return Some(Source::Blob {
                directory: doc.directory.clone(),
                revision: sr.git.comparison_revision.clone()?,
            });
        }
        return None;
    }
    if doc.mode == ChangeMode::Turn || server.is_none() {
        if let Some(text) = sr.working_text(&req.path).filter(|s| s.len() <= MAX_FILE) {
            return Some(Source::Captured(Arc::new(text.to_owned())));
        }
        if doc.mode == ChangeMode::Turn {
            return None;
        }
    }
    let primary = server.and_then(|server| {
        if host.local_branch_review(&doc.session) {
            Some(Source::LocalWorking(doc.directory.clone()))
        } else {
            Some(Source::RemoteWorking(server.clone(), host.session_project_root(&doc.session)?))
        }
    });
    // Files can have the only complete source for an unchanged path. Never
    // substitute its working text for a deletion, rename or historical turn.
    if file.is_none()
        && !sr.diffs.files().iter().any(|f| f.old_path.as_deref() == Some(&req.path))
        && let Some(text) = host.loaded_working_text(&doc.session, &req.path).filter(|s| s.len() <= MAX_FILE)
    {
        let loaded = Arc::new(text.to_owned());
        return Some(match primary {
            Some(source) => Source::WithFallback(Box::new(source), loaded),
            None => Source::Captured(loaded),
        });
    }
    primary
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
    // The projected file may consist entirely of context windows, without an
    // attached file or even a canonical diff (reading/projection.rs).
    let reads = host.review().contexts.0.borrow();
    if let Some(doc) = &reads.document
        && Document::current(host, sid).as_ref() == Some(doc)
    {
        if let Some(version) = reads.sources.iter()
            .find(|s| s.path == path && s.side == side)
            .and_then(|s| s.version.get())
        {
            return Some(version.to_string());
        }
        for (interval, status) in &reads.cache {
            if interval.side == side && interval.path == path && let Status::Ready(w) = status {
                return Some(w.version.to_string());
            }
        }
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

fn window(text: &str, req: &Interval, original_revision: bool, version: &Arc<str>) -> Status {
    let (start, end) = if let Some(excerpt) = &req.excerpt {
        let original = original_revision || req.source_version.as_deref() == Some(version.as_ref());
        match locate(text, req.start, req.end, excerpt, original) {
            Location::Matched { start, end } => (start, end),
            Location::Unplaced(reason) => return Status::Unavailable(reason),
            Location::Pending => return Status::Pending,
        }
    } else {
        (req.start, req.end)
    };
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
    Status::Ready(Arc::new(Window { first, start, end, total, text: window, version: version.clone() }))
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
    if reads.lanes.iter().any(|lane| matches!(&lane.state, State::Reading(j) if j.interval == req)) {
        return Status::Pending;
    }
    if !explicit
        && (reads.cache.len() >= MAX_ENTRIES || reads.bytes.saturating_add(req.bytes() + MAX_WINDOW + 1) > MAX_BYTES)
    {
        return Status::Unavailable("Comparison context budget reached");
    }
    let allowed = if explicit { WORKERS } else { WORKERS - 1 };
    let Some(index) = reads.lanes[..allowed].iter().rposition(|lane| matches!(lane.state, State::Idle)) else {
        return Status::Pending;
    };
    let (shared, source) = if let Some(i) = reads.sources.iter().position(|s| s.path == path && s.side == side) {
        let shared = reads.sources.remove(i).unwrap();
        (shared, None)
    } else {
        let Some(source) = source(host, &doc, &req) else {
            return Status::NoSource("Source unavailable for this comparison side");
        };
        let shared = Arc::new(Shared {
            path: path.into(), side, text: OnceLock::new(), version: OnceLock::new(),
        });
        (shared, Some(source))
    };
    if reads.sources.len() == WORKERS - 1 {
        reads.sources.pop_front();
    }
    reads.sources.push_back(shared.clone());
    if source.is_none() && shared.text.get().is_none() {
        return Status::Pending;
    }
    let original_revision = side == Side::Old
        && doc.mode != ChangeMode::Turn
        && source_version.and_then(|v| v.strip_prefix("git:")).is_some_and(|version| {
            host.review().sessions.get(sid).and_then(|sr| sr.git.comparison_revision.as_deref()) == Some(version)
        });
    let lane = &mut reads.lanes[index];
    step(&mut lane.state, Event::Start(Box::new(Pending { document: doc, interval: req.clone(), kind })));
    lane.work.request(req, move |req| {
        let text = shared.text.get_or_init(|| source?.text(&req.path));
        match text {
            Some(text) => {
                let version = shared.version.get_or_init(|| content_version(text).into());
                window(text, &req, original_revision, version)
            }
            None => Status::NoSource("Comparison source could not be read"),
        }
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
        .any(|lane| matches!(&lane.state, State::Reading(job) if job.document.session == sid))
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
        let Some(job) = step(&mut lane.state, Event::Finished) else { continue };
        if Document::current(host, &job.document.session).as_ref() != Some(&job.document) {
            continue;
        }
        let bytes = job.interval.bytes()
            + match &result {
                Status::Ready(w) => w.text.capacity() + w.version.len(),
                _ => 0,
            };
        if job.kind == ReadKind::Explicit {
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
