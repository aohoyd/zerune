//! Session-owned plan proposals. Use the same session/pane placement as
//! official `packages/app/src/runtime/plugin/panels.tsx`. Proposal responses follow
//! Zeron's `apps/zgx/ui/screens/chat/ext_plan_review.luau`: an action or receipt
//! belongs to one immutable proposal.
mod composer;
mod markdown;
pub(crate) use composer::{cards, hint, send_ready, submit_composer};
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
    // A provider can dismiss the panel before acknowledging its submission.
    submitted: HashMap<(Session, String), crate::prompt_history::Entry>,
    // Rune's editor lens also receives a final blur after its node unmounts.
    spare: TextEdit,
}

struct Review {
    id: String,
    lines: SourceLines,
    formatted: Vec<markdown::Line>,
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
}

enum Event {
    Act(Action),
    Submit(crate::prompt_history::Entry),
    Delivered(Result<(), String>),
    Dismiss,
}

enum Effect {
    FocusEditor,
    Deliver(Decision, crate::prompt_history::Entry),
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
            (Phase::Reading | Phase::Failed(_), Event::Submit(draft)) => {
                let mut feedback = draft.text.trim().to_owned();
                for (line, body) in &self.notes {
                    if !feedback.is_empty() {
                        feedback.push_str("\n\n");
                    }
                    feedback.push_str(&format!(
                        "Line {}\n> {}\n{}",
                        line + 1,
                        self.lines.line(*line as u32 + 1).unwrap_or_default(),
                        body
                    ));
                }
                let decision = if feedback.is_empty() {
                    Decision::Approve
                } else {
                    Decision::Reject(feedback)
                };
                self.phase = Phase::Sending;
                return Some(Effect::Deliver(decision, draft));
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
    let server = app.route.server().unwrap_or_else(|| crate::servers::runtime::active(app));
    (server.clone(), session.to_owned())
}

fn shown(app: &App, owner: &Session) -> bool {
    matches!(&*app.route, crate::Route::Session { id, server } if id == &owner.1 && server == &owner.0)
}

// Panel state uses bare session IDs. Only update a parked entry
// when no other server's tab can own it.
fn can_update_parked(app: &App, owner: &Session) -> bool {
    app.active_session_id() != Some(owner.1.as_str())
        && !app.tabs.iter().any(|tab| tab.id == owner.1 && tab.server != owner.0)
}

pub(crate) fn present(
    app: &mut App,
    session: &str,
    proposal: &str,
    markdown: &str,
    submit: impl Fn(&mut App, &str, &str, Decision, &mut Tx) + 'static,
) {
    present_on(
        app,
        crate::servers::runtime::active(app).clone(),
        session,
        proposal,
        markdown,
        submit,
    );
}

pub(crate) fn present_on(
    app: &mut App,
    server: ServerKey,
    session: &str,
    proposal: &str,
    markdown: &str,
    submit: impl Fn(&mut App, &str, &str, Decision, &mut Tx) + 'static,
) {
    let owner = (server, session.to_owned());
    let visible = shown(app, &owner);
    let parked = can_update_parked(app, &owner);
    let reviews = &mut app.kernel.slots.get_mut(&REVIEWS).sessions;
    if reviews.get(&owner).is_some_and(|r| r.id == proposal) {
        return;
    }
    reviews.insert(
        owner,
        Review {
            id: proposal.to_owned(),
            lines: SourceLines::new(markdown),
            formatted: markdown::parse(markdown),
            notes: BTreeMap::new(),
            phase: Phase::Reading,
            submit: Rc::new(submit),
        },
    );
    let open = |app: &mut App| {
        app.open_side_tab_for_session(session, TAB, Some(SessionPane::Side), false, false)
    };
    if visible {
        app.composer.focused = false;
        open(app);
    } else if parked {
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
    complete_on(app, crate::servers::runtime::active(app).clone(), session, proposal, result, tx);
}

pub(crate) fn complete_on(
    app: &mut App,
    server: ServerKey,
    session: &str,
    proposal: &str,
    result: Result<(), String>,
    tx: &mut Tx,
) {
    let owner = (server, session.to_owned());
    let submitted = app
        .kernel
        .slots
        .get_mut(&REVIEWS)
        .submitted
        .remove(&(owner.clone(), proposal.to_owned()));
    if result.is_ok()
        && let Some(draft) = submitted
    {
        composer::clear_delivered(app, &owner, &draft);
    }
    dispatch(app, &owner, proposal, Event::Delivered(result), tx);
}

pub(crate) fn dismiss(app: &mut App, session: &str, proposal: &str, tx: &mut Tx) {
    dismiss_on(app, crate::servers::runtime::active(app).clone(), session, proposal, tx);
}

pub(crate) fn dismiss_on(
    app: &mut App,
    server: ServerKey,
    session: &str,
    proposal: &str,
    tx: &mut Tx,
) {
    dispatch(
        app,
        &(server, session.to_owned()),
        proposal,
        Event::Dismiss,
        tx,
    );
}

pub(crate) fn pending(app: &App, session: &str) -> bool {
    app.kernel
        .slots
        .get(&REVIEWS)
        .sessions
        .contains_key(&key(app, session))
}

pub(crate) fn pending_on(app: &App, server: &ServerKey, session: &str) -> bool {
    app.kernel.slots.get(&REVIEWS).sessions.contains_key(&(server.clone(), session.to_owned()))
}

pub(crate) fn providers(mut providers: Vec<crate::panels::PanelRegistration>) -> Vec<crate::panels::PanelRegistration> {
    providers.push(crate::panels::PanelRegistration::new(PLUGIN, 11, SessionPane::Side, true));
    providers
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
        Some(Effect::Deliver(decision, draft)) => {
            let submit = review.submit.clone();
            app.kernel
                .slots
                .get_mut(&REVIEWS)
                .submitted
                .insert((owner.clone(), proposal.to_owned()), draft);
            submit(app, &owner.1, proposal, decision, tx);
        }
        Some(Effect::Close) => {
            app.kernel.slots.get_mut(&REVIEWS).sessions.remove(owner);
            if shown(app, owner) {
                app.close_side_tab(TAB, tx);
                if app.narrow_view() == TAB {
                    app.select_narrow_view(&owner.1, "session", tx);
                }
            } else if can_update_parked(app, owner)
                && let Some(side) = app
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

#[cfg(not(target_arch = "wasm32"))]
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
