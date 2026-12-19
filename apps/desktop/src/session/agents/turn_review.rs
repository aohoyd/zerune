//! One local journal per displayed route. The answer can move to a steered
//! message while the capture stays bound to its original prompt sequence.
use super::{Link, STATE};
use crate::{App, Route, review::turns};
use opencode_kernel::{KernelBuilder, Slot};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use session_view::turn_diff::{self, AnswerDiffs};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) fn identity() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Outcome {
    Changed {
        files: u32,
        additions: u32,
        deletions: u32,
    },
    Empty,
    Unavailable,
    Expired,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct Summary {
    pub seq: i64,
    completed: i64,
    pub message: Box<str>,
    pub answer: Box<str>,
    pub preview: Box<str>,
    pub outcome: Outcome,
    pub overlap: bool,
}

#[derive(PartialEq, Deserialize)]
pub(crate) struct Catalog {
    pub generation: i64,
    pub project: Box<str>,
    visible: Option<i64>,
    pub enabled: bool,
    pub turns: Box<[Summary]>,
    #[serde(skip)]
    answer_stamp: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Action {
    Enable,
    Disable,
    Clear,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Scope {
    pub owner: u64,
    pub session: Box<str>,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Listing(Scope, u64, Option<Catalog>),
    Listed(Scope, Option<Catalog>),
}

static SUMMARIES: Slot<State> = Slot::new();

// The engine owns this preference, including for chats started outside the
// current window. A fresh profile can change it before its first local chat.
#[derive(Default, PartialEq)]
enum Capture {
    #[default]
    Enabled,
    Disabled,
}

static CAPTURE: Slot<Capture> = Slot::new();

pub(crate) fn capture_enabled(s: &App) -> bool {
    matches!(s.kernel.slots.get(&CAPTURE), Capture::Enabled)
}

pub(crate) fn set_capture(s: &mut App, enabled: bool) {
    let cmd = json!({"op":"setTurnCapture","enabled":enabled,"id":{"turnCapture":true}});
    if let Err(error) = super::command(s, cmd) {
        crate::status_toast::fail(s, opencode_i18n::t!("rune.settings.experimental.row.turnCapture.title"), &error);
    }
}

pub(super) fn register(b: &mut KernelBuilder<App>) {
    b.register_slot(&CAPTURE);
    b.register_slot(&SUMMARIES);
    b.register_slot(&turns::SELECTION);
    b.schedule(crate::tick::stage::INGEST_STREAM, "turn_reviews.poll", poll)
        .after("local_agents.poll");
}

impl State {
    fn scope(&self) -> Option<&Scope> {
        match self {
            Self::Idle => None,
            Self::Listing(scope, ..) | Self::Listed(scope, ..) => Some(scope),
        }
    }

    fn catalog(&self) -> Option<&Catalog> {
        match self {
            Self::Idle => None,
            Self::Listing(_, _, catalog) | Self::Listed(_, catalog) => catalog.as_ref(),
        }
    }
}

enum Event {
    Route(Option<Scope>),
    Refresh,
    Reply(u64, Option<Catalog>, Option<i64>),
}

#[derive(Default)]
struct Effects {
    close: bool,
    list: Option<(Scope, u64)>,
}

fn step(state: &mut State, event: Event) -> Effects {
    let mut fx = Effects::default();
    *state = match (std::mem::take(state), event) {
        (_, Event::Route(scope)) => {
            fx.close = true;
            if let Some(scope) = scope {
                let request = identity();
                fx.list = Some((scope.clone(), request));
                State::Listing(scope, request, None)
            } else {
                State::Idle
            }
        }
        (State::Listed(scope, catalog) | State::Listing(scope, _, catalog), Event::Refresh) => {
            let request = identity();
            fx.list = Some((scope.clone(), request));
            State::Listing(scope, request, catalog)
        }
        (State::Listing(scope, expected, old), Event::Reply(request, catalog, selected))
            if expected == request =>
        {
            fx.close = old.as_ref().is_some_and(|old| {
                catalog.as_ref().is_none_or(|next| {
                    old.project != next.project || old.generation != next.generation
                        || selected.is_some_and(|seq| next.visible != Some(seq)
                            && !next.turns.iter().any(|row| row.seq == seq))
                })
            });
            State::Listed(scope, catalog)
        }
        (old, _) => old,
    };
    fx
}

pub(crate) fn send(s: &App, owner: u64, cmd: Value) -> bool {
    matches!(&s.kernel.slots.untracked(&STATE).link,Link::Online(c) if c.owner==owner && c.send(cmd,None).is_ok())
}

fn apply(s: &mut App, event: Event) {
    let fx = step(s.kernel.slots.get_mut(&SUMMARIES), event);
    if fx.close {
        turns::close(s);
    }
    if let Some((scope, request)) = fx.list {
        let pin = s.kernel.slots.untracked(&turns::SELECTION).pin()
            .map(|p| (p.summary.seq, p.summary.completed));
        let rediscover = s.kernel.slots.untracked(&SUMMARIES).catalog().is_none();
        let cmd = json!({"id":{"turnList":request,"pin":pin.map(|p|p.0)},"op":"listTurnReviews",
            "session":scope.session,"pin":pin,"rediscover":rediscover});
        if !send(s, scope.owner, cmd) {
            apply(s, Event::Reply(request, None, None));
        }
    }
}

fn current(s: &App) -> Option<(u64, &str)> {
    let Link::Online(c) = &s.kernel.slots.untracked(&STATE).link else {
        return None;
    };
    let Route::Session { server, id } = rune::Tracked::untracked(&s.route) else {
        return None;
    };
    if !server.is_sidecar() || !super::local(s) || super::panel_owner(s, id) != Some(id.as_str()) {
        return None;
    }
    Some((c.owner, id))
}

fn poll(s: &mut App, _now: f64, _tx: &mut rune::Tx) -> bool {
    let current = current(s);
    let known = s
        .kernel
        .slots
        .untracked(&SUMMARIES)
        .scope()
        .map(|scope| (scope.owner, scope.session.as_ref()));
    if current != known {
        let scope = current.map(|(owner, session)| Scope {
            owner,
            session: session.into(),
        });
        apply(s, Event::Route(scope));
        return true;
    }
    turns::poll(s)
}

pub(crate) fn scope<'a>(s: &'a App, sid: &str) -> Option<&'a Scope> {
    let scope = s.kernel.slots.untracked(&SUMMARIES).scope()?;
    (scope.session.as_ref() == sid && current(s) == Some((scope.owner, sid))).then_some(scope)
}

pub(crate) fn catalog<'a>(s: &'a App, sid: &str) -> Option<&'a Catalog> {
    scope(s, sid)?;
    s.kernel.slots.get(&SUMMARIES).catalog()
}

impl Summary {
    fn counts(&self) -> Option<turn_diff::Summary> {
        let Outcome::Changed { files, additions, deletions } = self.outcome else { return None };
        (files != 0).then_some(turn_diff::Summary { key: self.seq, files, additions, deletions })
    }
}

impl AnswerDiffs for Catalog {
    fn stamp(&self) -> u64 {
        self.answer_stamp
    }

    fn for_answer(&self, message: &str) -> Option<turn_diff::Summary> {
        self.turns.iter().find(|row| &*row.answer == message)?.counts()
    }

    fn visit(&self, visit: &mut dyn FnMut(&str, turn_diff::Summary)) {
        for row in &self.turns {
            if let Some(counts) = row.counts() {
                visit(&row.answer, counts);
            }
        }
    }
}

// packages/desktop/features/settings/src/lib.rs defaults server diffs to off.
// Only an absent preference lets a local chat show summaries by default.
pub(crate) fn show_diffs(s: &App) -> bool {
    s.settings.turn_diffs.unwrap_or_else(|| current(s).is_some())
}

pub(crate) fn answer_diffs<'a>(s: &'a App, sid: &str) -> Option<&'a dyn AnswerDiffs> {
    let _paused = rune::tracked::Paused::new();
    if s.settings.turn_diffs == Some(false) { return None; }
    scope(s, sid)?;
    let catalog = s.kernel.slots.untracked(&SUMMARIES).catalog()?;
    Some(catalog)
}

pub(crate) fn open_answer(s: &mut App, sid: &str, answer: &str, seq: i64, tx: &mut rune::Tx) {
    let Some(catalog) = catalog(s, sid) else { return };
    if catalog.turns.iter().any(|row| row.seq == seq && &*row.answer == answer) {
        turns::open(s, sid, seq, tx);
    } else {
        crate::status_toast::fail(s, opencode_i18n::t!("rune.review.turn.title"), opencode_i18n::t!("rune.review.turn.expired"));
    }
}

pub(crate) fn configure(s: &mut App, sid: &str, action: Action) {
    let Some(scope) = scope(s, sid) else { return };
    let Some(catalog) = catalog(s, sid) else {
        return;
    };
    let cmd = json!({"op":"configureTurnReview","session":sid,"generation":catalog.generation,"project":catalog.project,
        "action":action,"id":{"turnPolicy":scope.owner,"session":sid}});
    if !send(s, scope.owner, cmd) {
        crate::status_toast::fail(s, "Agent engine", "Agent engine disconnected");
    }
}

pub(super) fn receive(s: &mut App, update: &mut Value) -> bool {
    if update["id"]["turnCapture"] == true {
        if let Some(error) = update["error"].as_str() {
            crate::status_toast::fail(s, opencode_i18n::t!("rune.settings.experimental.row.turnCapture.title"), error);
        }
        return true;
    }
    if update["turnReviewsChanged"].is_number() {
        if let Some(enabled) = update["turnCapture"].as_bool() {
            let value = if enabled { Capture::Enabled } else { Capture::Disabled };
            if *s.kernel.slots.untracked(&CAPTURE) != value {
                *s.kernel.slots.get_mut(&CAPTURE) = value;
            }
        }
        if s.kernel.slots.untracked(&SUMMARIES).scope().is_some() {
            apply(s, Event::Refresh);
        }
        return true;
    }
    if let Some(request) = update["id"]["turnList"].as_u64() {
        let mut catalog = serde_json::from_value::<Catalog>(update["result"].take())
            .ok()
            .filter(|c| c.turns.len() <= 20);
        if let Some(catalog) = &mut catalog {
            // A steer can change the final answer independently of the prompt.
            // Use the same ID as live delivery and journal replay.
            for row in &mut catalog.turns {
                row.answer = super::timeline::assistant_id(&row.answer).into_boxed_str();
            }
            let mut h = std::hash::DefaultHasher::new();
            catalog.visit(&mut |id, counts| (id, counts).hash(&mut h));
            catalog.answer_stamp = h.finish();
        }
        // Expiry can remove the row without hiding its journal events. If the
        // selection changed in flight, request visibility for the new pin.
        let selected = s.kernel.slots.untracked(&turns::SELECTION).pin().map(|p| p.summary.seq);
        if selected.is_some() && selected != update["id"]["pin"].as_i64()
            && matches!(s.kernel.slots.untracked(&SUMMARIES), State::Listing(_, expected, _) if *expected == request)
        {
            apply(s, Event::Refresh);
        } else {
            apply(s, Event::Reply(request, catalog, selected));
        }
        return true;
    }
    if let Some(owner) = update["id"]["turnPolicy"].as_u64() {
        if let Some(sid) = update["id"]["session"].as_str()
            && current(s) == Some((owner, sid))
        {
            if let Some(error) = update["error"].as_str() {
                crate::status_toast::fail(s, "Agent engine", error);
                let scope = scope(s, sid).cloned();
                apply(s, Event::Route(scope));
            } else {
                apply(s, Event::Refresh);
            }
        }
        return true;
    }
    turns::receive(s, update)
}

pub(crate) fn version(s: &App) -> u64 {
    s.kernel.slots.version(&SUMMARIES)
}

#[cfg(feature = "perf-monitor")]
impl Summary {
    pub(crate) fn retained_bytes(&self) -> usize {
        self.message.len() + self.answer.len() + self.preview.len()
    }
}

#[cfg(feature = "perf-monitor")]
pub(crate) fn retained_bytes(s: &App) -> usize {
    let Some(state) = s.kernel.slots.try_untracked(&SUMMARIES) else {
        return 0;
    };
    state.scope().map_or(0, |scope| scope.session.len())
        + state.catalog().map_or(0, |c| {
            c.project.len() + size_of_val(c.turns.as_ref())
                + c.turns.iter().map(Summary::retained_bytes).sum::<usize>()
        })
        + turns::retained_bytes(s)
}
