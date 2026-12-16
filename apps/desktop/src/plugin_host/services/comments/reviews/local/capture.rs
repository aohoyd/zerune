//! Save the original source evidence once, before the store's insert-if-absent.
//! As in packages/desktop/apps/desktop/src/plugin_host/services/comments.rs,
//! keep the caller's session and ID through deferred work.
use super::{App, LINE_COMMENTS, MAX_EXCERPT, review};
use crate::review::{ChangeMode, ReviewHost, context};
use opencode_kernel::{KernelBuilder, Slot};
use opencode_kit::{model::SessionInfo, path, servers::ServerKey};
use opencode_storage::Done;
use rune::Latest;
use std::collections::VecDeque;

struct Evidence {
    excerpt: String,
    version: Option<String>,
}

fn lines(text: &str, start: u32, end: u32) -> Option<Evidence> {
    let version = context::selected_source_version(text)?;
    let mut lines = text.lines().skip(start as usize - 1);
    let mut excerpt = String::new();
    for n in start..=end {
        let line = lines.next()?;
        if n != start {
            excerpt.push('\n');
        }
        if excerpt.len() + line.len() > MAX_EXCERPT {
            return None;
        }
        excerpt.push_str(line);
    }
    Some(Evidence { excerpt, version: Some(version) })
}

fn loaded(app: &App, sid: &str, placement: &review::Placement) -> Option<Evidence> {
    let review::Placement::Line { path, side, start_line, end_line, .. } = placement else {
        return None;
    };
    let (a, b) = (*start_line, *end_line);
    let sr = app.kernel.slots.get(&crate::review::REVIEW).sessions.get(sid);
    let side = super::side(*side);
    if let Some(file) = super::file(app, sid, path, side) {
        if let Some(excerpt) = super::capture(file, side, a, b) {
            return Some(Evidence { excerpt, version: context::anchor_version(app, sid, path, side) });
        }
        if let Some(text) = file.text(side) {
            return lines(text, a, b);
        }
    }
    if side == rune_kit::diff::Side::Old {
        return None;
    }
    if let Some(text) = sr.and_then(|s| s.working_text(path)) {
        return lines(text, a, b);
    }
    if sr.is_some_and(|s| s.mode == ChangeMode::Turn) {
        return None;
    }
    lines(working_text(app, sid, path)?, a, b)
}

pub(crate) fn working_text<'a>(app: &'a App, sid: &str, path: &str) -> Option<&'a str> {
    super::owner(app, sid)?;
    let root = app.session_project_root(sid)?;
    let dir = &app.session(sid)?.directory;
    let absolute = path::absolute(&root, path);
    let relative = path::strip_dir(&absolute, dir)?;
    let docs = &app.kernel.slots.untracked(&crate::files::FILES).sessions.get(sid)?.docs;
    let doc = docs.get(relative)?;
    doc.content().is_text().then(|| doc.text())
}

type Read = Box<dyn FnOnce() -> Option<Evidence> + Send>;

#[cfg(not(target_arch = "wasm32"))]
fn working_bytes(root: &str, path: &str, submitted: std::time::SystemTime) -> Option<Vec<u8>> {
    use crate::plugin_host::services::workspace_fs::read_bytes_confined_limit;
    let target = path::absolute(root, path);
    let stamp = || {
        let verified = browser_policy::verify_within_root(&target, root, true)?;
        let meta = std::fs::symlink_metadata(verified).ok()?;
        let modified = meta.modified().ok()?;
        let created = meta.created().ok();
        (meta.is_file() && modified <= submitted && created.is_none_or(|t| t <= submitted))
            .then_some((modified, meta.len(), created))
    };
    // The worker can wait behind other findings. Replacement lines must never
    // become the saved excerpt for a location supplied before the edit.
    let before = stamp()?;
    let bytes = read_bytes_confined_limit(root, path, 2 * 1024 * 1024).ok()?;
    (before == stamp()? && before.1 == bytes.len() as u64).then_some(bytes)
}

fn reader(app: &App, sid: &str, directory: &str, placement: &review::Placement, working: bool) -> Option<Read> {
    let review::Placement::Line { path, side, start_line, end_line, .. } = placement else {
        return None;
    };
    let sr = app.kernel.slots.get(&crate::review::REVIEW).sessions.get(sid);
    if directory.is_empty() || (!working && sr.is_some_and(|s| s.mode == ChangeMode::Turn)) {
        return None;
    }
    let path = path.clone();
    let (a, b) = (*start_line, *end_line);
    let server = ReviewHost::live_server(app)?;
    #[cfg(not(target_arch = "wasm32"))]
    if server.is_local() || crate::servers::runtime::active(app).is_sidecar() {
        // Keep the start of this millisecond as the cutoff. Later sub-millisecond
        // writes could already belong to a replacement file.
        let submitted = std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_millis(
            opencode_platform::wall_ms().try_into().ok()?,
        ))?;
        let home = app.home.to_string();
        let directory = directory.to_owned();
        let revision = match side {
            review::Side::Old => Some(sr?.git.comparison_revision.clone()?),
            review::Side::New => None,
        };
        return Some(Box::new(move || {
            use opencode_feature_open_in::pinned_local_root;
            let home = (!home.is_empty()).then_some(home.as_str());
            let dir = pinned_local_root(&directory, home)?;
            if let Some(rev) = revision {
                return lines(&context::revision_text(dir, rev, &path)?, a, b);
            }
            let root = match crate::review::branch::checkout_root(std::path::Path::new(&dir)) {
                Some(path) => pinned_local_root(path.to_str()?, home)?,
                None => dir,
            };
            let bytes = working_bytes(&root, &path, submitted)?;
            if bytes.contains(&0) {
                return None;
            }
            lines(std::str::from_utf8(&bytes).ok()?, a, b)
        }));
    }
    if *side == review::Side::Old {
        return None;
    }
    let root = app.session_project_root(sid)?;
    let server = server.clone();
    Some(Box::new(move || lines(&context::remote_text(server, root, &path)?, a, b)))
}

struct Entry {
    comment: review::Comment,
    done: Option<Done>,
}

impl Entry {
    fn save(mut self, app: &mut App, evidence: Option<Evidence>) {
        if let Some(evidence) = evidence
            && let review::Placement::Line { excerpt, source_version, .. } = &mut self.comment.placement
            && source_version.as_ref().is_none_or(|v| evidence.version.as_ref() == Some(v))
        {
            *excerpt = evidence.excerpt;
            *source_version = evidence.version;
        }
        let id = self.comment.id.clone();
        app.kernel.slots.get_mut(&LINE_COMMENTS).reviews.insert_record(self.comment);
        if let Some(done) = self.done {
            super::super::confirm_saved(app, &id, done);
        }
    }
}

struct Pending {
    entry: Entry,
    server: ServerKey,
    directory: String,
    revision: Option<(u64, u64)>,
}

fn revision(app: &App, sid: &str, placement: &review::Placement) -> Option<(u64, u64)> {
    // Only the historical reader uses the comparison. Opening Review can load
    // a new diff while a working-tree read is still in flight.
    if !matches!(placement, review::Placement::Line { side: review::Side::Old, .. }) {
        return None;
    }
    let sr = app.kernel.slots.get(&crate::review::REVIEW).sessions.get(sid)?;
    Some((sr.document_generation(), sr.load.loaded_revision()?.1))
}

impl Pending {
    fn current(&self, app: &App) -> bool {
        let review::Snapshot::Local { local } = &self.entry.comment.snapshot else {
            return false;
        };
        let sid = &local.session;
        *crate::servers::runtime::active(app) == self.server
            && revision(app, sid, &self.entry.comment.placement) == self.revision
            && app.session(sid).map_or_else(
                || self.server.is_sidecar(),
                |info| info.directory == self.directory && super::owner(app, sid).as_ref() == Some(local),
            )
    }
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Reading {
        active: Box<Pending>,
        waiting: VecDeque<(Box<Pending>, Read)>,
    },
}

pub(crate) enum Caller<'a> {
    Plugin,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Journal(Option<&'a SessionInfo>),
}

enum Event<'a> {
    Submit(Box<Pending>, Read, Caller<'a>),
    Finished,
}

enum Effect {
    Start(Read),
    Wait,
    Save(Box<Pending>, Option<Read>),
    Fallback(Box<Pending>),
}

fn step(state: &mut State, event: Event<'_>) -> Effect {
    match (state, event) {
        (s @ State::Idle, Event::Submit(active, read, _)) => {
            *s = State::Reading { active, waiting: VecDeque::new() };
            Effect::Start(read)
        }
        (State::Reading { active, waiting }, Event::Submit(job, read, caller)) => {
            // The bridge replays the whole journal on each change and reconnect.
            // Keep the first capture and answer over the latest bridge channel.
            if !matches!(caller, Caller::Plugin)
                && let Some(previous) =
                    std::iter::once(active).chain(waiting.iter_mut().map(|(p, _)| p)).find(|p| {
                        p.entry.comment.id == job.entry.comment.id
                            && p.entry.comment.snapshot == job.entry.comment.snapshot
                    })
            {
                previous.entry.done = job.entry.done;
                return Effect::Wait;
            }
            if waiting.len() >= 32 {
                return Effect::Fallback(job);
            }
            waiting.push_back((job, read));
            Effect::Wait
        }
        (s, Event::Finished) => {
            let State::Reading { active, mut waiting } = std::mem::take(s) else {
                return Effect::Wait;
            };
            let next = waiting.pop_front().map(|(active, read)| {
                *s = State::Reading { active, waiting };
                read
            });
            Effect::Save(active, next)
        }
    }
}

#[derive(Default)]
struct Queue {
    state: State,
    worker: Latest<Option<Evidence>>,
}
static QUEUE: Slot<Queue> = Slot::new();

pub(crate) fn register(builder: &mut KernelBuilder<App>) {
    builder.register_slot(&QUEUE);
    builder.add_setup("comments.capture", |app, wake| {
        app.kernel.slots.get(&QUEUE).worker.set_waker(wake);
    });
    builder.schedule(crate::tick::stage::INGEST_SESSION_PRE, "comments.capture", |app, _, tx| {
        let queue = app.kernel.slots.untracked(&QUEUE);
        if matches!(queue.state, State::Idle) {
            return false;
        }
        let Some(result) = queue.worker.take() else {
            return false;
        };
        let Effect::Save(job, next) = step(&mut app.kernel.slots.get_mut(&QUEUE).state, Event::Finished) else {
            return false;
        };
        if let Some(read) = next {
            app.kernel.slots.get_mut(&QUEUE).worker.request((), move |_| read());
        }
        #[cfg(not(target_arch = "wasm32"))]
        let current = crate::servers::runtime::with_server_no_snap(app, &job.server, |app| job.current(app))
            .unwrap_or(false);
        #[cfg(target_arch = "wasm32")]
        let current = job.current(app);
        job.entry.save(app, result.filter(|_| current));
        tx.instant();
        true
    });
}

pub(crate) fn insert(app: &mut App, comment: review::Comment, caller: Caller<'_>, done: Option<Done>) {
    let entry = Entry { comment, done };
    let comment = &entry.comment;
    let origin = match caller {
        Caller::Journal(info) => info,
        Caller::Plugin => None,
    };
    if let review::Snapshot::Local { local } = &comment.snapshot
        && matches!(&comment.placement, review::Placement::Line {excerpt, ..} if excerpt.is_empty())
        && let Some(info) = app.session(&local.session).or(origin)
        && super::owner_for(app, info).as_ref() == Some(local)
    {
        let sid = &local.session;
        // A live agent addresses the checkout independently of the visible turn
        // and any cached Files or Review document. Fixtures have no checkout.
        let working = matches!(comment.author, review::Author::Agent { .. })
            && matches!(comment.placement, review::Placement::Line {
                side: review::Side::New, source_version: None, ..
            })
            && ReviewHost::live_server(app).is_some();
        if !working && let Some(evidence) = loaded(app, sid, &comment.placement) {
            entry.save(app, Some(evidence));
            return;
        }
        if let Some(read) = reader(app, sid, &info.directory, &comment.placement, working) {
            let job = Box::new(Pending {
                server: crate::servers::runtime::active(app).clone(),
                directory: info.directory.clone(),
                revision: revision(app, sid, &comment.placement),
                entry,
            });
            let queue = app.kernel.slots.get_mut(&QUEUE);
            match step(&mut queue.state, Event::Submit(job, read, caller)) {
                Effect::Start(read) => queue.worker.request((), move |_| read()),
                Effect::Fallback(job) => job.entry.save(app, None),
                _ => {}
            }
            return;
        }
    }
    entry.save(app, None);
}
