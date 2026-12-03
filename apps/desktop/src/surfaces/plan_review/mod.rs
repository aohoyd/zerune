//! Session-owned plan proposals. Use the same session/pane placement as
//! official `packages/app/src/runtime/plugin/panels.tsx`. Proposal responses follow
//! Zeron's `apps/zgx/ui/screens/chat/ext_plan_review.luau`: an action or receipt
//! belongs to one immutable proposal.
mod view;

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use opencode_code_view::SourceLines;
use opencode_kernel::{Feature, KernelBuilder, Slot};
use opencode_kit::servers::ServerKey;
use rune::{TextEdit, Tx};

use crate::App;
use crate::panels::{CloseButtonMode, PanelTabDesc, SessionPane};

pub(crate) const PLUGIN: &str = "plan-review";
pub(crate) const TAB: &str = "plan-review:proposal";
pub(crate) const TITLE: &str = "Plan Review";
pub(crate) static REVIEWS: Slot<Reviews> = Slot::new();

pub(crate) enum Decision {
    Approve,
    Reject(String),
}

type Submit = dyn Fn(&mut App, &str, &str, Decision, &mut Tx);
type Session = (ServerKey, String);

#[derive(Default)]
pub(crate) struct Reviews {
    sessions: HashMap<Session, Review>,
    // Rune's editor lens also receives a final blur after its node unmounts.
    spare: TextEdit,
}

struct Review {
    id: String,
    lines: SourceLines,
    notes: BTreeMap<usize, String>,
    phase: Phase,
    submit: Rc<Submit>,
}

enum Phase {
    Reading,
    Editing { line: usize, field: TextEdit },
    Sending,
    Failed(String),
}

#[derive(Clone, Copy)]
enum Action {
    Edit(usize),
    Remove(usize),
    Save,
    Cancel,
    Submit,
}

enum Event {
    Act(Action),
    Delivered(Result<(), String>),
    Dismiss,
}

enum Effect {
    FocusEditor,
    Deliver(Decision),
    Close,
}

impl Review {
    fn step(&mut self, event: Event) -> Option<Effect> {
        match (&self.phase, event) {
            (Phase::Reading | Phase::Failed(_), Event::Act(Action::Edit(line)))
                if line < self.lines.len() as usize =>
            {
                let mut field = TextEdit::new(self.notes.get(&line).map_or("", String::as_str));
                field.focused = true;
                self.phase = Phase::Editing { line, field };
                return Some(Effect::FocusEditor);
            }
            (Phase::Reading | Phase::Failed(_), Event::Act(Action::Remove(line))) => {
                self.notes.remove(&line);
            }
            (Phase::Editing { line, field }, Event::Act(Action::Save))
                if !field.text.trim().is_empty() =>
            {
                self.notes.insert(*line, field.text.trim().to_owned());
                self.phase = Phase::Reading;
            }
            (Phase::Editing { .. }, Event::Act(Action::Cancel)) => self.phase = Phase::Reading,
            (Phase::Reading | Phase::Failed(_), Event::Act(Action::Submit)) => {
                let decision = if self.notes.is_empty() {
                    Decision::Approve
                } else {
                    let mut feedback =
                        String::from("Please revise the plan to address these comments:");
                    for (line, body) in &self.notes {
                        feedback.push_str(&format!(
                            "\n\nLine {}\n> {}\n{}",
                            line + 1,
                            self.lines.line(*line as u32 + 1).unwrap_or_default(),
                            body
                        ));
                    }
                    Decision::Reject(feedback)
                };
                self.phase = Phase::Sending;
                return Some(Effect::Deliver(decision));
            }
            (_, Event::Dismiss) | (Phase::Sending, Event::Delivered(Ok(()))) => {
                return Some(Effect::Close);
            }
            (Phase::Sending, Event::Delivered(Err(error))) => self.phase = Phase::Failed(error),
            _ => {}
        }
        None
    }
}

fn key(app: &App, session: &str) -> Session {
    #[cfg(not(target_arch = "wasm32"))]
    if crate::session::agents::managed(session) {
        // The local-agent journal is shared across Rune's server tabs. A
        // receipt can arrive while a different OpenCode server is selected.
        return (ServerKey::sidecar(), session.to_owned());
    }
    (
        crate::servers::runtime::active(app).clone(),
        session.to_owned(),
    )
}

pub(crate) fn present(
    app: &mut App,
    session: &str,
    proposal: &str,
    markdown: &str,
    submit: impl Fn(&mut App, &str, &str, Decision, &mut Tx) + 'static,
) {
    let owner = key(app, session);
    let reviews = &mut app.kernel.slots.get_mut(&REVIEWS).sessions;
    if reviews.get(&owner).is_some_and(|r| r.id == proposal) {
        return;
    }
    reviews.insert(
        owner,
        Review {
            id: proposal.to_owned(),
            lines: SourceLines::new(markdown),
            notes: BTreeMap::new(),
            phase: Phase::Reading,
            submit: Rc::new(submit),
        },
    );
    let open = |app: &mut App| {
        app.open_side_tab_for_session(session, TAB, Some(SessionPane::Side), false, false)
    };
    if app.active_session_id() == Some(session) {
        app.composer.focused = false;
        open(app);
    } else {
        app.keeping_keyboard(open);
    }
}

pub(crate) fn complete(
    app: &mut App,
    session: &str,
    proposal: &str,
    result: Result<(), String>,
    tx: &mut Tx,
) {
    let owner = key(app, session);
    dispatch(app, &owner, proposal, Event::Delivered(result), tx);
}

pub(crate) fn dismiss(app: &mut App, session: &str, proposal: &str, tx: &mut Tx) {
    dispatch(app, &key(app, session), proposal, Event::Dismiss, tx);
}

pub(crate) fn pending(app: &App, session: &str) -> bool {
    app.kernel
        .slots
        .get(&REVIEWS)
        .sessions
        .contains_key(&key(app, session))
}

pub(crate) fn list(app: &App, session: &str) -> Vec<PanelTabDesc> {
    pending(app, session)
        .then(|| {
            PanelTabDesc::new("proposal", TITLE)
                .icon(crate::panels::icon_by_name(Some("review")))
                .closable(CloseButtonMode::None)
        })
        .into_iter()
        .collect()
}

fn dispatch(app: &mut App, owner: &Session, proposal: &str, event: Event, tx: &mut Tx) {
    let Some(review) = app
        .kernel
        .slots
        .get_mut(&REVIEWS)
        .sessions
        .get_mut(owner)
        .filter(|r| r.id == proposal)
    else {
        return;
    };
    let effect = review.step(event);
    tx.instant();
    match effect {
        Some(Effect::FocusEditor) => tx.focus(view::FIELD, true),
        Some(Effect::Deliver(decision)) => {
            let submit = review.submit.clone();
            submit(app, &owner.1, proposal, decision, tx);
        }
        Some(Effect::Close) => {
            app.kernel.slots.get_mut(&REVIEWS).sessions.remove(owner);
            if app.active_session_id() == Some(owner.1.as_str()) {
                app.close_side_tab(TAB, tx);
                if app.narrow_view() == TAB {
                    app.select_narrow_view(&owner.1, "session", tx);
                }
            } else if let Some(side) = app
                .kernel
                .slots
                .get_mut(&crate::panels::SIDE)
                .sessions
                .get_mut(&owner.1)
            {
                side.tab_state = crate::panels::tabs::close_session_tab(&side.tab_state, TAB);
            }
        }
        None => {}
    }
}

pub(crate) use view::render;

pub(crate) struct PlanReviewFeature;

impl Feature<App> for PlanReviewFeature {
    fn id(&self) -> &'static str {
        "feature.plan-review"
    }
    fn register(&self, builder: &mut KernelBuilder<App>) {
        builder.register_slot(&REVIEWS);
    }
}

rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("plan-review", |app| {
        crate::open_scene(app);
        app.finish_stream();
        if let Some(session) = app.active_session_id().map(str::to_owned) {
            present(app, &session, "example-plan", "# Workspace search\n\n1. Add a search field above the file list.\n2. Filter files as the user types.\n3. Keep the current selection when it still matches.", |app, session, id, _, tx| {
                complete(app, session, id, Ok(()), tx);
            });
        }
    })
]);
