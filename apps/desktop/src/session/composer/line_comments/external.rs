//! Selections whose editor belongs to a plan or plugin instead of a session file.
use super::selection::{self, Effect, Event, State};
use crate::App;
use opencode_kernel::Slot;
use opencode_ui::palette::Pal;
use rune::{Cx, El, Tx};

pub(super) static SELECTION: Slot<State<Action>> = Slot::new();

pub(crate) struct Action {
    pub viewer: String,
    pub backward: bool,
    pub label: &'static str,
    pub open: Box<dyn FnOnce(&mut App, &mut Tx)>,
}

pub(crate) fn update(app: &mut App, viewer: &str, action: Option<Action>, tx: &mut Tx) {
    if let Some(action) = action {
        dispatch(app, Event::Release(action, tx.clock()), tx);
    } else if matches!(app.kernel.slots.untracked(&SELECTION),
        State::Settling { offer, .. } | State::Shown(offer) if offer.viewer == viewer)
    {
        dismiss(app, tx);
    }
}

fn dispatch(app: &mut App, event: Event<Action>, tx: &mut Tx) {
    match selection::step(app.kernel.slots.get_mut(&SELECTION), event) {
        Effect::Wait(due) => tx.wake_at(due),
        Effect::Open(action) => {
            tx.clear_text_selection();
            (action.open)(app, tx);
        }
        Effect::Redraw | Effect::None => {}
    }
}

pub(super) fn active(app: &App) -> bool {
    app.kernel.slots.get(&SELECTION).is_active()
}

pub(super) fn dismiss(app: &mut App, tx: &mut Tx) {
    dispatch(app, Event::Clear, tx);
}

pub(super) fn poll(app: &mut App, tx: &mut Tx) -> bool {
    let now = tx.clock();
    if app.kernel.slots.untracked(&SELECTION).due(now) {
        dispatch(app, Event::Tick(now), tx);
        return true;
    }
    false
}

pub(super) fn toolbar(app: &App, p: &Pal, cx: &mut Cx<App>) -> Option<El> {
    let State::Shown(action) = app.kernel.slots.get(&SELECTION) else { return None };
    selection::toolbar_with(p, cx, &action.viewer, action.backward, action.label, |app, tx| {
        dispatch(app, Event::Add, tx);
    })
}
