//! Session-owned plan proposals. Use the same session/pane placement as
//! official `packages/app/src/runtime/plugin/panels.tsx`. Proposal responses follow
//! Zeron's `apps/zgx/ui/screens/chat/ext_plan_review.luau`: an action or receipt
//! belongs to one immutable proposal.
mod composer;
mod markdown;
pub(crate) use composer::{cards, hint, send_ready, submit_composer};
mod editor;
mod selection;
mod view;
use selection::{Note, Range, Selection, TextSelection};
pub(crate) use selection::{handle_key, keys_active};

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
    notes: BTreeMap<Note, String>,
    selection: Selection,
    text: TextSelection,
    phase: Phase,
    submit: Rc<Submit>,
}

enum Phase {
    Reading,
    Editing(Box<editor::Draft>),
    Sending,
    Failed(String),
}

#[derive(Clone, Copy)]
enum Action {
    Select(Selection),
    Navigate(Selection),
    Text(TextSelection),
    Add(Range, usize),
    Edit(Note),
    FollowUp(Note),
    Menu(Note),
    Remove(Note),
    Outside,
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
    Clear,
    Reveal(Selection),
    Menu(Note),
    Deliver(Decision, crate::prompt_history::Entry),
    Close,
}

impl Review {
    fn editable(&self) -> bool {
        matches!(self.phase, Phase::Reading | Phase::Failed(_))
    }

    fn quote(&self, range: Range, feedback: &mut String, remaining: &mut usize) {
        const PREFIX: &str = "\n> ";
        for line in range.first..=range.last {
            if *remaining <= PREFIX.len() {
                feedback.push_str("\n[Plan text omitted]");
                break;
            }
            let source = self.lines.line(line as u32 + 1).unwrap_or_default();
            let end = source.floor_char_boundary(*remaining - PREFIX.len());
            feedback.push_str(PREFIX);
            feedback.push_str(&source[..end]);
            *remaining -= PREFIX.len() + end;
            if end < source.len() {
                feedback.push_str("\n[Plan text truncated]");
                break;
            }
        }
    }

    fn step(&mut self, event: Event) -> Option<Effect> {
        match (&self.phase, event) {
            (Phase::Reading | Phase::Failed(_), Event::Act(action)) => match action {
                Action::Select(at) | Action::Navigate(at) => {
                    if let Selection::Comment(note) = at
                        && !self.notes.contains_key(&note)
                    {
                        return None;
                    }
                    self.selection = at;
                    self.text = TextSelection::None;
                    if matches!(action, Action::Navigate(_)) {
                        return Some(Effect::Reveal(at));
                    }
                    return Some(Effect::Clear);
                }
                Action::Text(text) => self.text = text,
                Action::Add(range, line) if range.last < self.lines.len() as usize => {
                    let note = self.next_note(range);
                    self.phase = Phase::Editing(Box::new(editor::Draft::new(
                        note,
                        editor::Anchor::Source(line),
                        "",
                    )));
                    return Some(Effect::FocusEditor);
                }
                Action::Edit(note) | Action::FollowUp(note) => {
                    let body = self.notes.get(&note)?;
                    self.selection = Selection::Comment(note);
                    self.text = TextSelection::None;
                    let (id, text) = match action {
                        Action::FollowUp(_) => (self.next_note(note.range), ""),
                        _ => (note, body.as_str()),
                    };
                    self.phase = Phase::Editing(Box::new(editor::Draft::new(
                        id,
                        editor::Anchor::Card(note),
                        text,
                    )));
                    return Some(Effect::FocusEditor);
                }
                Action::Menu(note) if self.notes.contains_key(&note) => {
                    return Some(Effect::Menu(note));
                }
                Action::Remove(note) => {
                    self.notes.remove(&note);
                    if self.selection.selected(note) {
                        self.selection = Selection::Cursor(note.range.last);
                    }
                }
                _ => {}
            },
            (Phase::Editing(d), Event::Act(Action::Save)) if !d.field.text.trim().is_empty() => {
                self.notes.insert(d.note, d.field.text.trim().to_owned());
                self.selection = Selection::Comment(d.note);
                self.text = TextSelection::None;
                self.phase = Phase::Reading;
                return Some(Effect::Clear);
            }
            (Phase::Editing(d), Event::Act(action @ (Action::Cancel | Action::Outside)))
                if matches!(action, Action::Cancel) || d.field.text.is_empty() =>
            {
                self.text = TextSelection::None;
                self.phase = Phase::Reading;
                return Some(Effect::Clear);
            }
            (Phase::Reading | Phase::Failed(_), Event::Submit(draft)) => {
                let mut feedback = draft.text.trim().to_owned();
                // Limit copied plan text and quote prefixes to 64 KiB per decision.
                // Range labels and user feedback are always sent in full.
                let mut quote_bytes = 64 * 1024;
                let mut previous_range = None;
                for (note, body) in &self.notes {
                    if !feedback.is_empty() {
                        feedback.push_str("\n\n");
                    }
                    let range = note.range;
                    feedback.push_str(if range.first == range.last {
                        "Line "
                    } else {
                        "Lines "
                    });
                    feedback.push_str(&range.label());
                    // The note map orders follow-ups together by range.
                    if previous_range != Some(range) {
                        self.quote(range, &mut feedback, &mut quote_bytes);
                        previous_range = Some(range);
                    }
                    feedback.push('\n');
                    feedback.push_str(body);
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
            selection: Selection::None,
            text: TextSelection::None,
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
        Some(Effect::FocusEditor) => {
            app.composer.focused = false;
            tx.focus_when_shown(editor::FIELD, tx.by_keys());
        }
        Some(Effect::Clear) => {
            tx.clear_text_selection();
            if tx.focused() == Some(editor::FIELD) {
                tx.blur();
            }
        }
        Some(Effect::Reveal(at)) => {
            tx.clear_text_selection();
            let viewer = view::viewer(&owner.1, proposal);
            if let Some(line) = at.cursor() {
                tx.scroll_into_view_in(&viewer, format!("line-{line}"));
            }
            if let Selection::Comment(note) = at {
                tx.scroll_into_view_in(&viewer, note.key());
            }
        }
        Some(Effect::Menu(note)) => view::Target::new(owner.clone(), proposal).menu(app, note, tx),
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
        editor::register(builder);
    }
}

#[cfg(not(target_arch = "wasm32"))]
rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("plan-review", |app| {
        crate::open_scene(app);
        app.finish_stream();
        if let Some(session) = app.active_session_id().map(str::to_owned) {
            present(app, &session, "example-plan", "# Workspace search\n\n1. Add a search field above the file list.\n2. Filter files as the user types.\n3. Keep the current selection when it still matches.", |app, session, id, decision, tx| {
                complete(app, session, id, Ok(()), tx);
                let (title, feedback) = match decision {
                    Decision::Approve => ("Plan approved", None),
                    Decision::Reject(text) => ("Revision requested", Some(text)),
                };
                crate::status_toast::show(app, crate::status_toast::Entry::new(title, feedback, true), None);
            });
        }
    })
]);
