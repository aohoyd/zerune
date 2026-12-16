//! One shared source snapshot and at most 16 × 16 KiB of saved excerpts per lane.
//! A newer request for the same document supersedes its uncommitted results.
use super::{Anchor, FILES, File, context, document, locate};
use crate::App;
use rune::{Latest, Tx};
use std::{cell::RefCell, rc::Weak, sync::Arc};

const BATCH: usize = 16;

#[derive(Default)]
pub(super) struct Lane {
    state: RefCell<State>,
    worker: Latest<Batch>,
}

pub(super) struct Request {
    pub target: Weak<File>,
    pub sid: Box<str>,
    pub path: Box<str>,
    pub rows: Box<[Anchor]>,
}

struct Job {
    request: Request,
    next: usize,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Reading(Box<Job>),
}

struct Batch {
    version: Option<String>,
    ranges: Vec<Option<super::Range>>,
}

enum Event {
    Start(Request),
    Finished(Batch),
    Retire,
}

enum Effect {
    Read(Option<String>),
    Publish(Box<[Anchor]>),
    None,
}

fn step(state: &mut State, event: Event) -> Effect {
    match event {
        Event::Start(request) => {
            *state = State::Reading(Box::new(Job { request, next: 0 }));
            Effect::Read(None)
        }
        Event::Finished(batch) => {
            let State::Reading(job) = state else {
                return Effect::None;
            };
            for range in batch.ranges {
                job.request.rows[job.next].range = range;
                job.next += 1;
            }
            if job.next < job.request.rows.len() {
                return Effect::Read(batch.version);
            }
            let rows = std::mem::take(&mut job.request.rows);
            *state = State::Idle;
            Effect::Publish(rows)
        }
        Event::Retire => {
            *state = State::Idle;
            Effect::None
        }
    }
}

impl Lane {
    pub(super) fn set_waker(&self, wake: rune::Waker) {
        self.worker.set_waker(wake);
    }

    pub(super) fn available(&self, sid: &str, path: &str) -> bool {
        match &*self.state.borrow() {
            State::Idle => true,
            State::Reading(job) => {
                job.request.target.strong_count() == 0
                    || (&*job.request.sid == sid && &*job.request.path == path)
            }
        }
    }

    pub(super) fn start(&self, app: &App, request: Request, text: Arc<str>) {
        let effect = step(&mut self.state.borrow_mut(), Event::Start(request));
        self.apply(app, effect, text);
    }

    fn apply(&self, app: &App, effect: Effect, text: Arc<str>) {
        let Effect::Read(version) = effect else {
            return;
        };
        let state = self.state.borrow();
        let State::Reading(job) = &*state else { return };
        let inputs = job.request.rows[job.next..]
            .iter()
            .take(BATCH)
            .map(|r| {
                app.kernel
                    .slots
                    .untracked(&super::LINE_COMMENTS)
                    .reviews
                    .get(&r.id)
                    .map(|c| c.placement.clone())
            })
            .collect::<Vec<_>>();
        self.worker.request(inputs, move |placements| {
            let version = version.or_else(|| context::selected_source_version(&text));
            let ranges = placements
                .into_iter()
                .map(|p| locate(&p?, &text, version.as_deref()))
                .collect();
            Batch { version, ranges }
        });
    }

    fn poll(&self, app: &App) -> bool {
        let mut state = self.state.borrow_mut();
        let State::Reading(job) = &*state else {
            return false;
        };
        let req = &job.request;
        if req.target.strong_count() == 0 {
            step(&mut state, Event::Retire);
            self.worker.cancel();
            return false;
        }
        let Some(batch) = self.worker.take() else {
            return false;
        };
        let Some((file, current)) = req
            .target
            .upgrade()
            .zip(document(app, &req.sid, &req.path))
            .filter(|(file, current)| file.key == current.key)
        else {
            step(&mut state, Event::Retire);
            return false;
        };
        let effect = step(&mut state, Event::Finished(batch));
        drop(state);
        if let Effect::Publish(rows) = effect {
            return file.rows.set(rows).is_ok();
        }
        self.apply(app, effect, current.doc.shared_text());
        false
    }

    #[cfg(feature = "perf-monitor")]
    pub(super) fn bytes(&self) -> usize {
        match &*self.state.borrow() {
            State::Idle => 0,
            State::Reading(job) => {
                size_of::<Job>()
                    + job.request.sid.len()
                    + job.request.path.len()
                    + super::bytes(&job.request.rows)
            }
        }
    }
}

pub(super) fn poll(app: &mut App, tx: &mut Tx) -> bool {
    let cache = app.kernel.slots.untracked(&FILES);
    let mut changed = false;
    for lane in &cache.lanes {
        changed |= lane.poll(app);
    }
    if changed {
        let cache = app.kernel.slots.get_mut(&FILES);
        cache.revision = cache.revision.wrapping_add(1);
        tx.instant();
    }
    changed
}
