//! The server watch in packages/app/src/workspaces/files/model.tsx covers individual
//! open files. The local workspace tree and Review also need paths nobody has opened.
mod git;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use opencode_kernel::{KernelBuilder, Slot};
use rune::time::Instant;
use serde_json::json;

use super::FilesHost;
use crate::App;

static WATCH: Slot<State> = Slot::new();
type Changes = Arc<Mutex<Batch>>;
const RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Eq, Hash, PartialEq)]
enum ChangedPath { File(PathBuf), GitMetadata, WorkingIndex, Sibling }

enum Batch {
    Paths(HashMap<ChangedPath, bool>),
    Rewatch,
}

impl Default for Batch {
    fn default() -> Self {
        Self::Paths(HashMap::new())
    }
}

impl Batch {
    fn is_empty(&self) -> bool {
        matches!(self, Self::Paths(paths) if paths.is_empty())
    }

    fn record(
        &mut self,
        result: notify::Result<notify::Event>,
        physical: &Path,
        alias: Option<&Path>,
        git: Option<&git::Metadata>,
    ) {
        let Self::Paths(paths) = self else { return };
        let event = match result {
            Ok(event) => event,
            Err(error) => {
                if error.paths.is_empty()
                    || error
                        .paths
                        .iter()
                        .any(|path| path == physical || Some(path.as_path()) == alias)
                {
                    *self = Self::Rewatch;
                }
                return;
            }
        };
        // A queue overflow may have lost creates of subdirectories that need their own watch.
        if event.need_rescan() {
            *self = Self::Rewatch;
            return;
        }
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let structural = !matches!(
            event.kind,
            EventKind::Modify(
                notify::event::ModifyKind::Data(_) | notify::event::ModifyKind::Metadata(_)
            )
        );
        for path in event.paths {
            if Some(path.as_path()) == alias {
                *self = Self::Rewatch;
                return;
            }
            if let Some(metadata) = git.filter(|metadata| metadata.includes(&path)) {
                let change = if metadata.is_index(&path) { ChangedPath::WorkingIndex } else { ChangedPath::GitMetadata };
                paths.insert(change, true);
                continue;
            }
            let Ok(relative) = path.strip_prefix(physical) else {
                if git.and_then(|m| path.strip_prefix(&m.worktree).ok()).is_some_and(visible_path) {
                    paths.insert(ChangedPath::Sibling, true);
                }
                continue;
            };
            if relative.as_os_str().is_empty()
                && matches!(
                    event.kind,
                    EventKind::Remove(_)
                        | EventKind::Create(_)
                        | EventKind::Modify(notify::event::ModifyKind::Name(_))
                )
            {
                *self = Self::Rewatch;
                return;
            }
            if visible_path(relative) {
                if paths.len() >= 4096 {
                    *self = Self::Rewatch;
                    return;
                }
                *paths.entry(ChangedPath::File(relative.to_owned())).or_default() |= structural;
            }
        }
    }
}

fn visible_path(relative: &Path) -> bool {
    !relative.components().any(|c| matches!(c.as_os_str().to_str(), Some(".git" | ".hg" | "target" | "node_modules")))
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Files,
    Branch,
}

#[derive(Clone, Default)]
struct Target {
    directory: String,
    scope: Scope,
}

impl Target {
    fn matches(&self, desired: (&str, Scope)) -> bool {
        self.directory == desired.0 && self.scope == desired.1
    }
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Starting {
        root: Target,
        setup: Rc<rune::Latest<notify::Result<Active>>>,
    },
    Watching {
        root: Target,
        active: Active,
    },
    Retry {
        root: Target,
        due: Instant,
    },
}

struct Active {
    _watch: RecommendedWatcher,
    changes: Changes,
}

enum Event {
    Stop,
    Start(Target, rune::Waker),
    Started(notify::Result<Active>),
    Changed(Batch),
}

enum Effect {
    None,
    Register(
        Target,
        rune::Waker,
        Rc<rune::Latest<notify::Result<Active>>>,
    ),
    Refresh(String),
    Retry,
    RefreshAndRetry(String),
    Paths(String, HashMap<ChangedPath, bool>),
}

impl State {
    fn next_event(
        &self,
        desired: Option<(&str, Scope)>,
        wake: Option<&rune::Waker>,
        now: Instant,
        tx: &mut rune::Tx,
    ) -> Option<Event> {
        match (self, desired) {
            (Self::Idle, None) => None,
            (_, None) => Some(Event::Stop),
            (Self::Starting { root, setup }, Some(next)) if root.matches(next) => {
                setup.take().map(Event::Started)
            }
            (Self::Watching { root, active }, Some(next)) if root.matches(next) => {
                let mut batch = active.changes.lock().unwrap_or_else(|e| e.into_inner());
                (!batch.is_empty()).then(|| Event::Changed(std::mem::take(&mut *batch)))
            }
            (Self::Retry { root, due }, Some(next)) if root.matches(next) && now < *due => {
                tx.wake_after(*due - now);
                None
            }
            (_, Some(next)) => Some(Event::Start(Target { directory: next.0.to_owned(), scope: next.1 }, wake?.clone())),
        }
    }

    fn step(&mut self, event: Event, now: Instant) -> Effect {
        match (&mut *self, event) {
            (state, Event::Stop) => {
                *state = Self::Idle;
                Effect::None
            }
            (state, Event::Start(root, wake)) => {
                let setup = Rc::new(rune::Latest::new(wake.clone()));
                *state = Self::Starting {
                    root: root.clone(),
                    setup: setup.clone(),
                };
                Effect::Register(root, wake, setup)
            }
            (Self::Starting { root, .. }, Event::Started(result)) => {
                let root = std::mem::take(root);
                match result {
                    Ok(active) => {
                        *self = Self::Watching {
                            root: root.clone(),
                            active,
                        };
                        Effect::Refresh(root.directory)
                    }
                    Err(_) => {
                        *self = Self::Retry {
                            root,
                            due: now + RETRY_DELAY,
                        };
                        Effect::Retry
                    }
                }
            }
            (Self::Watching { root, .. }, Event::Changed(Batch::Rewatch)) => {
                let root = std::mem::take(root);
                *self = Self::Retry {
                    root: root.clone(),
                    due: now + RETRY_DELAY,
                };
                Effect::RefreshAndRetry(root.directory)
            }
            (Self::Watching { root, .. }, Event::Changed(Batch::Paths(paths))) => {
                Effect::Paths(root.directory.clone(), paths)
            }
            _ => Effect::None,
        }
    }
}

fn start(target: Target, wake: rune::Waker) -> notify::Result<Active> {
    let root = target.directory.as_str();
    let changes = Changes::default();
    let pending = changes.clone();
    let physical = std::fs::canonicalize(root)?;
    if !physical.is_dir() {
        return Err(notify::Error::path_not_found().add_path(physical));
    }
    // A symlink swap is reported at its directory entry, outside the target's tree.
    let logical = Path::new(root);
    let alias = match logical.parent().zip(logical.file_name()) {
        Some((parent, name)) => {
            Some(std::fs::canonicalize(parent)?.join(name)).filter(|entry| entry != &physical)
        }
        None => None,
    };
    let alias_parent = alias.as_deref().and_then(Path::parent).map(Path::to_owned);
    let git = match target.scope {
        Scope::Branch => git::Metadata::discover(&physical).map(Arc::new),
        Scope::Files => None,
    };
    let metadata = git.clone();
    let directory = physical.clone();
    let mut watch = notify::recommended_watcher(move |event| {
        let mut batch = pending.lock().unwrap_or_else(|e| e.into_inner());
        let was_empty = batch.is_empty();
        batch.record(event, &directory, alias.as_deref(), metadata.as_deref());
        let should_wake = was_empty && !batch.is_empty();
        drop(batch);
        if should_wake {
            wake();
        }
    })?;
    // Some backends only deliver removal of a directory to a watch on its parent.
    if let Some(parent) = &alias_parent {
        watch.watch(parent, RecursiveMode::NonRecursive)?;
    }
    if let Some(parent) = physical
        .parent()
        .filter(|p| Some(*p) != alias_parent.as_deref())
    {
        let _ = watch.watch(parent, RecursiveMode::NonRecursive);
    }
    watch.watch(&physical, RecursiveMode::Recursive)?;
    if let Some(git) = git {
        // A quota on optional repository watches must leave the session watch active.
        let _ = git.register(&mut watch, &physical);
    }
    if std::fs::canonicalize(logical)? != physical {
        return Err(notify::Error::generic(
            "workspace root changed during watch setup",
        ));
    }
    Ok(Active {
        _watch: watch,
        changes,
    })
}

pub(super) fn register(builder: &mut KernelBuilder<App>) {
    builder.register_slot(&WATCH);
    builder
        .schedule(
            crate::tick::stage::INGEST_PAGES,
            "files.local_watch",
            |app, _, tx| poll(app, tx),
        )
        .after("jobs.poll");
}

fn poll(app: &mut App, tx: &mut rune::Tx) -> bool {
    let root = app
        .active_session_id()
        .filter(|_| !app.settings_open())
        .filter(|_| app.review_shown() || (app.narrow() && app.narrow_view().starts_with("file")))
        .filter(|_| app.live_server().is_some_and(|s| s.is_local()))
        .and_then(|sid| {
            let directory = app.session_directory(sid).filter(|root| Path::new(root).is_absolute())?;
            let branch = app.kernel.slots.get(&crate::review::REVIEW).sessions.get(sid)
                .is_some_and(|s| s.mode == crate::review::ChangeMode::Branch)
                && (app.is_review_active() || (app.narrow() && app.narrow_view().starts_with("review")));
            Some((directory, if branch { Scope::Branch } else { Scope::Files }))
        });
    let now = Instant::now();
    let Some(event) = app
        .kernel
        .slots
        .get(&WATCH)
        .next_event(root, app.waker.as_ref(), now, tx)
    else {
        return false;
    };
    match app.kernel.slots.get_mut(&WATCH).step(event, now) {
        Effect::None => false,
        Effect::Register(root, wake, setup) => {
            setup.request(root, move |target| start(target, wake));
            false
        }
        Effect::Retry => {
            tx.wake_after(RETRY_DELAY);
            true
        }
        Effect::RefreshAndRetry(root) => {
            refresh_workspace(app, &root);
            tx.wake_after(RETRY_DELAY);
            true
        }
        Effect::Refresh(root) => {
            // Cover the gap before registration, including edits made during a retry.
            refresh_workspace(app, &root);
            true
        }
        Effect::Paths(root, paths) => {
            let location = json!({ "directory": root });
            for (path, structural) in paths {
                if matches!(path, ChangedPath::Sibling | ChangedPath::WorkingIndex) { continue; }
                let ChangedPath::File(relative) = path else {
                    if let Some(sid) = app.active_session_id().map(str::to_owned) {
                        crate::review::branch::refs_changed(app, &sid);
                    }
                    continue;
                };
                let file = Path::new(&root).join(relative);
                let event = if structural { "structural" } else { "change" };
                super::watch::changed(
                    app,
                    &json!({ "file": file.to_str(), "event": event, "eventLocation": location }),
                );
            }
            app.note_review_event("filesystem.changed", &json!({ "eventLocation": location }));
            true
        }
    }
}

fn refresh_workspace(app: &mut App, root: &str) {
    for (sid, path) in super::watch::open_tabs(app) {
        if app.session_directory(&sid).is_some_and(|dir| {
            opencode_kit::path::contains(root, &opencode_kit::path::absolute(dir, &path))
        }) && !super::data::is_outside(&path)
            && app
                .files()
                .sessions
                .get(&sid)
                .is_some_and(|ws| ws.docs.contains_key(&path))
        {
            super::watch::reload(app, &sid, &path);
        }
    }
    let data = json!({ "eventLocation": { "directory": root } });
    super::watch::changed(app, &data);
    app.note_review_event("filesystem.changed", &data);
}
