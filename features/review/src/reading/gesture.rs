//! Rune dispatches a normal press for both clicks. Defer mouse expansion so
//! the row stays under the pointer until the double press can supersede it.
use super::{SessionReview, TextWork};
use crate::ReviewHost;
use rune::{Tx, time::Instant};
use rune_kit::diff::Expand;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Gap {
    Context(usize),
    Comments(usize),
}

pub(crate) struct Target {
    sid: Box<str>,
    projection: usize,
    file: usize,
    gap: Gap,
}

#[derive(Default)]
pub(crate) enum State {
    #[default]
    Idle,
    Waiting {
        target: Box<Target>,
        due: Instant,
    },
}

enum Event {
    Click(Target, Instant),
    Activate(Target, bool),
    Timeout,
    Cancel,
}

enum Effect {
    Wake,
    Reveal(Target, bool),
    None,
}

const CLICK_DELAY: Duration = Duration::from_millis(300);

fn step(state: &mut State, event: Event) -> Effect {
    let previous = std::mem::take(state);
    match event {
        Event::Click(target, now) => {
            *state = State::Waiting { target: Box::new(target), due: now + CLICK_DELAY };
            Effect::Wake
        }
        Event::Activate(target, all) => Effect::Reveal(target, all),
        Event::Timeout => match previous {
            State::Waiting { target, .. } => Effect::Reveal(*target, false),
            State::Idle => Effect::None,
        },
        Event::Cancel => Effect::None,
    }
}

pub fn press_gap(host: &mut dyn ReviewHost, sid: &str, file: usize, gap: Gap, double: bool, tx: &mut Tx) {
    if host.active_session_id() != Some(sid) {
        return;
    }
    let Some(sr) = host.review().sessions.get(sid) else { return };
    let target = Target { sid: sid.into(), projection: sr.display().files_ptr(), file, gap };
    let event = if double || tx.mods().shift {
        Event::Activate(target, true)
    } else if tx.press_point().is_none() || tx.touch_tap() {
        Event::Activate(target, false)
    } else {
        Event::Click(target, Instant::now())
    };
    dispatch(host, event, tx);
}

pub(crate) fn poll(host: &mut dyn ReviewHost, tx: &mut Tx) -> bool {
    let State::Waiting { target, due } = &host.review().gesture else { return false };
    if host.active_session_id() != Some(&target.sid) {
        return dispatch(host, Event::Cancel, tx);
    }
    if Instant::now() < *due {
        return false;
    }
    let event = if host.review_surface_visible() { Event::Timeout } else { Event::Cancel };
    dispatch(host, event, tx)
}

fn dispatch(host: &mut dyn ReviewHost, event: Event, tx: &mut Tx) -> bool {
    let target = match step(&mut host.review_mut().gesture, event) {
        Effect::Wake => {
            tx.wake_after(CLICK_DELAY);
            return false;
        }
        Effect::None => return false,
        Effect::Reveal(target, all) => (target, all),
    };
    let (Target { sid, projection, file, gap }, all) = target;
    let Some(sr) = host.review_mut().sessions.get_mut(&*sid) else { return false };
    let super::State::Continuous { doc, .. } = &sr.git.reading else { return false };
    if doc.files_ptr() != projection || doc.only().is_some_and(|f| f != file) || doc.collapsed(file) {
        return false;
    }
    let fetch = sr.expand_gap(file, gap, all);
    if fetch {
        crate::request_file_text(host, file);
    }
    tx.instant();
    true
}

impl SessionReview {
    /// Returns whether the owner needs to supply file text.
    pub fn expand_gap(&mut self, file: usize, gap: Gap, all: bool) -> bool {
        match gap {
            Gap::Context(i) => {
                let how = if all {
                    Expand::All
                } else if i == 0 {
                    Expand::Up
                } else {
                    Expand::Down
                };
                self.display_mut().reveal_review_gap(file, i, how)
            }
            Gap::Comments(index) => {
                let fetch = self.reveal_comment(file, index, all);
                if fetch && let super::State::Continuous { work, .. } = &mut self.git.reading {
                    *work = TextWork::Reveal { file, index, all };
                }
                fetch
            }
        }
    }

    pub fn finish_reveal(&mut self, path: &str) {
        let super::State::Continuous { work, doc, .. } = &mut self.git.reading else { return };
        let TextWork::Reveal { file, index, all } = *work else { return };
        if doc.files()[file].path() != path {
            return;
        }
        *work = TextWork::Idle;
        if doc.can_expand(file) {
            self.reveal_comment(file, index, all);
        }
    }
}
