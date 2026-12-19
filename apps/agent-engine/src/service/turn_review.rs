//! A local turn belongs to its initiating journal row, even if a steer moves
//! Live.message. See packages/desktop/crates/session-view/src/turn_diff.rs.
mod commands;
use super::{Live, Manager, Run, Turn, queue, turn};
use crate::store::Store;
use crate::store::turn_review::{Capture, Key, State as Policy};
use crate::turn_review::{
    capture::{self, Baseline, Comparison, Worktree},
    diff,
};
use anyhow::Result;
use serde_json::json;
use std::{collections::HashMap, path::PathBuf};
use tokio::task::{JoinError, JoinSet};
use crate::CancellationToken;

#[derive(Default)]
pub(super) struct Reviews {
    states: HashMap<String, State>,
    pub jobs: JoinSet<Reply>,
}

#[derive(Clone)]
pub(super) struct Ticket {
    capture: Capture,
    root: Option<PathBuf>,
    overlap: bool,
}

struct Dispatch {
    run: Box<(Live, Run)>,
    reuse: Option<bool>,
}

enum State {
    Released,
    Discovering(Dispatch, Vec<String>),
    Starting(Dispatch, Ticket, CancellationToken),
    Running(Ticket, Box<Baseline>),
    Unavailable(Ticket),
    Finishing(Ticket, i64, CancellationToken, Option<Dispatch>),
    Resumed(Option<Ticket>, Option<Dispatch>),
}

enum Event {
    Prepare(Dispatch),
    Discovered(Option<(Ticket, Option<Worktree>)>),
    Started(Option<Box<Baseline>>),
    Done(i64),
    Ended(Option<Box<Comparison>>),
    Resume(Option<Ticket>),
    Stop,
    Abandon(i64),
    Discard,
    Invalidate(Option<String>),
    Overlap,
}

#[derive(Default)]
struct Effects {
    cancel: Option<CancellationToken>,
    work: Option<Work>,
    send: Option<Dispatch>,
    next: Option<Dispatch>,
    interrupt: Option<Dispatch>,
    save: Option<(Ticket, i64, Option<Box<Comparison>>)>,
}

enum Work {
    Discover(PathBuf),
    Start(Worktree, CancellationToken),
    End(Box<Baseline>, CancellationToken),
}

pub(super) enum Reply {
    Configure(Box<commands::Configuration>),
    Found(Key, Result<Option<Worktree>>),
    Started(Key, Option<Box<Baseline>>),
    Ended(Key, Option<Box<Comparison>>),
    Saved(Result<bool>),
}

impl State {
    fn seq(&self) -> Option<i64> {
        match self {
            Self::Discovering(dispatch, _) => Some(dispatch.run.1.seq),
            Self::Starting(_, t, _)
            | Self::Running(t, _)
            | Self::Unavailable(t)
            | Self::Finishing(t, ..)
            | Self::Resumed(Some(t), _) => Some(t.capture.key.seq),
            _ => None,
        }
    }

    fn ticket(&self) -> Option<&Ticket> {
        match self {
            Self::Starting(_, t, _)
            | Self::Running(t, _)
            | Self::Unavailable(t)
            | Self::Finishing(t, ..)
            | Self::Resumed(Some(t), _) => Some(t),
            _ => None,
        }
    }
}

fn step(state: &mut State, event: Event) -> Effects {
    use State::*;
    let mut fx = Effects::default();
    let old = std::mem::replace(state, Released);
    *state = match (old, event) {
        (Released, Event::Prepare(dispatch)) => {
            fx.work = Some(Work::Discover(dispatch.run.1.request.cwd.clone().into()));
            Discovering(dispatch, Vec::new())
        }
        (Finishing(t, seq, cancel, None), Event::Prepare(dispatch)) => {
            Finishing(t, seq, cancel, Some(dispatch))
        }
        (Discovering(mut dispatch, _), Event::Discovered(Some((ticket, None)))) => {
            dispatch.run.0.review = Some(ticket.clone());
            fx.send = Some(dispatch);
            Unavailable(ticket)
        }
        (Discovering(dispatch, _), Event::Discovered(Some((ticket, Some(checkout))))) => {
            let cancel = CancellationToken::new();
            fx.work = Some(Work::Start(checkout, cancel.clone()));
            Starting(dispatch, ticket, cancel)
        }
        (Discovering(dispatch, _), Event::Discovered(None)) => {
            fx.send = Some(dispatch);
            Released
        }
        (Starting(mut dispatch, ticket, cancel), Event::Started(before)) => {
            dispatch.run.0.review = Some(ticket.clone());
            fx.send = Some(dispatch);
            match before {
                Some(before) => Running(ticket, before),
                None => {
                    fx.cancel = Some(cancel);
                    Unavailable(ticket)
                }
            }
        }
        (Running(ticket, before), Event::Done(seq)) => {
            // Stopping the provider must not cancel the final snapshot.
            let cancel = CancellationToken::new();
            fx.work = Some(Work::End(before, cancel.clone()));
            Finishing(ticket, seq, cancel, None)
        }
        (Unavailable(ticket), Event::Done(seq) | Event::Abandon(seq))
        | (Running(ticket, _), Event::Abandon(seq)) => {
            fx.save = Some((ticket, seq, None));
            Released
        }
        (Finishing(ticket, seq, cancel, next), Event::Ended(comparison)) => {
            if comparison.is_none() {
                fx.cancel = Some(cancel);
            }
            fx.save = Some((ticket, seq, comparison));
            fx.next = next;
            Released
        }
        // Codex can report a fresh turn only after steer_as_new_turn has sent it.
        // Neither the missing start nor an in-flight previous end can be trusted.
        (old, Event::Resume(resumed)) => {
            let next = match old {
                Finishing(t, seq, cancel, next) => {
                    fx.save = Some((t, seq, None));
                    fx.cancel = Some(cancel);
                    next
                }
                Starting(mut dispatch, ticket, cancel) => {
                    fx.cancel = Some(cancel);
                    dispatch.run.0.review = Some(ticket);
                    Some(dispatch)
                }
                Discovering(dispatch, _) => Some(dispatch),
                _ => None,
            };
            Resumed(resumed, next)
        }
        (Resumed(t, next), Event::Done(seq) | Event::Abandon(seq)) => {
            fx.save = t.map(|ticket| (ticket, seq, None));
            // The baseline of a prompt reserved before Codex resumed is stale.
            if let Some(ticket) = next.as_ref().and_then(|d| d.run.0.review.clone()) {
                fx.send = next;
                Unavailable(ticket)
            } else {
                fx.next = next;
                Released
            }
        }
        (Discovering(dispatch, _), Event::Stop) => {
            fx.interrupt = Some(dispatch);
            Released
        }
        (Starting(mut dispatch, ticket, cancel), Event::Stop) => {
            fx.cancel = Some(cancel);
            dispatch.run.0.review = Some(ticket);
            fx.interrupt = Some(dispatch);
            Released
        }
        (Finishing(t, seq, cancel, next), Event::Stop) => {
            fx.interrupt = next;
            Finishing(t, seq, cancel, None)
        }
        (Resumed(t, next), Event::Stop) => {
            fx.interrupt = next;
            Resumed(t, None)
        }
        (Discovering(dispatch, _), Event::Invalidate(None)) => {
            fx.send = Some(dispatch);
            Released
        }
        (Discovering(dispatch, mut invalid), Event::Invalidate(Some(project))) => {
            if invalid.len() < 32 {
                invalid.push(project);
                Discovering(dispatch, invalid)
            } else {
                fx.send = Some(dispatch);
                Released
            }
        }
        (Starting(dispatch, _, cancel), Event::Invalidate(_)) => {
            fx.cancel = Some(cancel);
            fx.send = Some(dispatch);
            Released
        }
        (Finishing(_, _, cancel, next), Event::Invalidate(_)) => {
            fx.cancel = Some(cancel);
            fx.next = next;
            Released
        }
        (Resumed(_, next), Event::Invalidate(_)) => Resumed(None, next),
        (Running(..) | Unavailable(_), Event::Invalidate(_)) => Released,
        (old, Event::Discard) => {
            if let Starting(_, _, cancel) | Finishing(_, _, cancel, _) = old {
                fx.cancel = Some(cancel);
            }
            Released
        }
        (mut old, Event::Overlap) => {
            if let Starting(_, t, _)
            | Running(t, _)
            | Unavailable(t)
            | Finishing(t, ..)
            | Resumed(Some(t), _) = &mut old
            {
                t.overlap = true;
            }
            old
        }
        (old, _) => old,
    };
    fx
}

impl Reviews {
    pub(super) fn pending(&self, session: &str) -> bool {
        matches!(
            self.states.get(session),
            Some(
                State::Discovering(..)
                    | State::Starting(..)
                    | State::Finishing(_, _, _, Some(_))
                    | State::Resumed(_, Some(_))
            )
        )
    }

    pub(super) fn finishing(&self, session: &str) -> bool {
        matches!(self.states.get(session), Some(State::Finishing(..)))
    }

    fn overlap(&mut self, ticket: &mut Ticket) {
        // packages/desktop/apps/desktop/src/surfaces/review/mod.rs resolves
        // the active worktree independently of the shared project setting.
        for (session, state) in &mut self.states {
            if ticket.root.is_some()
                && session != &ticket.capture.key.session
                && state.ticket().is_some_and(|t| t.root == ticket.root)
            {
                step(state, Event::Overlap);
                ticket.overlap = true;
            }
        }
    }
}

impl Manager {
    pub(super) fn recover_reviews(&mut self) {
        for result in [capture::cleanup(&self.path), self.store.recover_reviews()] {
            if let Err(error) = result {
                crate::diagnostics::failure(&self.path, "recover turn reviews", &error);
            }
        }
    }

    pub(super) fn prepare_run(&mut self, run: Box<(Live, Run)>, reuse: Option<bool>) {
        let session = run.1.session.clone();
        self.review_event(&session, Event::Prepare(Dispatch { run, reuse }));
    }

    pub(super) fn end_review(&mut self, session: &str, seq: i64) {
        self.review_event(session, Event::Done(seq));
    }

    pub(super) fn abandon_review(&mut self, session: &str, seq: i64) {
        self.review_event(session, Event::Abandon(seq));
    }

    pub(super) fn drop_review(&mut self, session: &str) {
        self.review_event(session, Event::Discard);
    }

    pub(super) fn resumed_review(&mut self, session: &str, seq: i64, ticket: Option<Ticket>) {
        let resumed = ticket.and_then(|mut t| {
            t.capture.key.seq = seq;
            t.overlap = false;
            self.store.reserve_review(&t.capture).ok()?.then_some(t)
        });
        self.review_event(session, Event::Resume(resumed));
    }

    fn invalidate_reviews(&mut self, project: Option<&str>) {
        let sessions: Vec<_> = self
            .reviews
            .states
            .iter()
            .filter(|(_, s)| {
                project.is_none_or(|project| matches!(s, State::Discovering(..))
                    || s.ticket().is_some_and(|t| t.capture.project == project))
            })
            .map(|(session, _)| session.clone())
            .collect();
        for session in sessions {
            self.review_event(&session, Event::Invalidate(project.map(str::to_owned)));
        }
    }

    pub(super) fn stop_preparing(&mut self) -> Result<()> {
        for session in self.reviews.states.keys().cloned().collect::<Vec<_>>() {
            self.stop_pending(&session)?;
        }
        Ok(())
    }

    pub(super) fn stop_pending(&mut self, session: &str) -> Result<()> {
        if let Some(dispatch) = self.review_event(session, Event::Stop) {
            let (live, _) = *dispatch.run;
            let seq = self.store.append(
                session,
                &live.message,
                &json!({"type":"done","status":"interrupted"}),
                None,
            )?;
            if let Some(ticket) = live.review {
                self.save_review(ticket, seq, None);
            }
        }
        Ok(())
    }

    fn reserve(
        &self,
        key: Key,
        discovery: Result<Option<Worktree>>,
    ) -> Result<Option<(Ticket, Option<Worktree>)>> {
        let (project, checkout) = match discovery {
            Ok(Some(tree)) => (tree.project.clone(), Some(tree)),
            Ok(None) => return Ok(None),
            Err(_) => {
                let Some(project) = self.store.saved_review_project(&key.session)? else {
                    return Ok(None);
                };
                (project, None)
            }
        };
        if let Some(State::Discovering(_, invalid)) = self.reviews.states.get(&key.session)
            && invalid.contains(&project)
        {
            return Ok(None);
        }
        let pref = self.store.review_preference(&project)?;
        let capture = Capture {
            key,
            project,
            generation: pref.generation,
        };
        if pref.state == Policy::Disabled || !self.store.reserve_review(&capture)? {
            return Ok(None);
        }
        Ok(Some((
            Ticket {
                capture,
                root: checkout.as_ref().map(|tree| tree.root.clone()),
                overlap: false,
            },
            checkout,
        )))
    }

    pub(super) fn review_reply(&mut self, reply: Result<Reply, JoinError>) {
        let (key, event) = match reply {
            Ok(Reply::Configure(request)) => {
                if let Err(error) = self.configured(*request) {
                    crate::diagnostics::failure(&self.path, "configure turn review", &error);
                }
                return;
            }
            Ok(Reply::Found(key, checkout)) => {
                if !matches!(self.reviews.states.get(&key.session), Some(State::Discovering(d, _)) if d.run.1.seq == key.seq)
                {
                    return;
                }
                let reserved = self
                    .reserve(key.clone(), checkout)
                    .inspect_err(|error| {
                        crate::diagnostics::failure(&self.path, "reserve turn review", error)
                    })
                    .ok()
                    .flatten();
                (key, Event::Discovered(reserved))
            }
            Ok(Reply::Started(key, before)) => (key, Event::Started(before)),
            Ok(Reply::Ended(key, comparison)) => (key, Event::Ended(comparison)),
            Ok(Reply::Saved(Err(error))) => {
                crate::diagnostics::failure(&self.path, "publish turn review", &error);
                return;
            }
            _ => return,
        };
        if self.reviews.states.get(&key.session).and_then(State::seq) == Some(key.seq) {
            self.review_event(&key.session, event);
        }
    }

    fn review_event(&mut self, session: &str, mut event: Event) -> Option<Dispatch> {
        if let Event::Discovered(Some((t, _))) | Event::Resume(Some(t)) = &mut event {
            self.reviews.overlap(t);
        }
        let mut state = self
            .reviews
            .states
            .remove(session)
            .unwrap_or(State::Released);
        let mut fx = step(&mut state, event);
        // Check before discovery, including queued sends released by Finishing.
        // A settings read failure must never block the prompt or capture private text.
        if matches!(fx.work, Some(Work::Discover(_))) && !self.store.turn_capture_enabled().unwrap_or(false) {
            fx = step(&mut state, Event::Invalidate(None));
        }
        if let Some(cancel) = fx.cancel {
            cancel.cancel();
        }
        if let Some(work) = fx.work {
            let key = Key {
                session: session.to_owned(),
                seq: state.seq().expect("active capture"),
            };
            let db = self.path.clone();
            self.reviews.jobs.spawn(async move {
                match work {
                    Work::Discover(cwd) => Reply::Found(key, Worktree::discover(cwd).await),
                    Work::Start(tree, cancel) => {
                        Reply::Started(key, tree.start(db, cancel).await.ok().map(Box::new))
                    }
                    Work::End(before, cancel) => {
                        Reply::Ended(key, before.finish(cancel).await.ok().map(Box::new))
                    }
                }
            });
        }
        if !matches!(state, State::Released) {
            self.reviews.states.insert(session.to_owned(), state);
        }
        if let Some((ticket, done, comparison)) = fx.save {
            self.save_review(ticket, done, comparison);
        }
        if let Some(dispatch) = fx.send {
            self.deliver_run(session, dispatch);
        }
        if let Some(next) = fx.next {
            self.review_event(session, Event::Prepare(next));
        }
        fx.interrupt
    }

    fn save_review(&mut self, ticket: Ticket, done: i64, comparison: Option<Box<Comparison>>) {
        let path = self.path.clone();
        self.reviews.jobs.spawn_blocking(move || {
            let files = comparison.and_then(|comparison| diff::compare(*comparison).ok());
            Reply::Saved(
                Store::open(&path).and_then(|mut db| {
                    db.publish_review(&ticket.capture, done, ticket.overlap, files)
                }),
            )
        });
    }

    fn deliver_run(&mut self, session: &str, dispatch: Dispatch) {
        let (live, run) = *dispatch.run;
        if let Some(reconfigure) = dispatch.reuse
            && let Some(prev) = self.live.get_mut(session)
            && matches!(prev.state, Turn::Settled(_))
            && !prev.cancel.is_cancelled()
            && prev
                .steering
                .try_send(queue::steer(&live.request, &live.message, reconfigure))
                .is_ok()
        {
            prev.request = live.request;
            prev.message = live.message;
            prev.proposal = live.proposal;
            prev.review = live.review;
            let _ = turn::step(&mut prev.state, turn::Event::Begin);
            return;
        }
        // A persistent harness may have closed while its next baseline was being read.
        if let Some(prev) = self.live.get(session) {
            prev.cancel.cancel();
        }
        self.launch(live, run);
    }
}
