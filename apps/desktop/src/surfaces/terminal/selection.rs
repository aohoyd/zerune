//! packages/gui-plugins/src/terminal/quote-machine.ts settles a released selection
//! for 150 ms. Mount the row in native chrome so a modifier change or hover
//! doesn't re-enter the terminal plugin or its cached screen.
use std::rc::Rc;

use opencode_feature_annotations::{QuoteHost, selection_composer as composer};
use opencode_kernel::{EscapeLayer, KernelBuilder, OverlayRegistration, Slot};
use opencode_ui::compact_comment::selection as ui;
use rune::{Cx, El, Tx};
use terminal::SelectionOp;

use super::{TERMINAL, TerminalSurfaceHost, TerminalTab, grid, panel_key};
use crate::{
    App,
    quote::comment::{Anchor, Bounds},
};

static SELECTION: Slot<State> = Slot::new();

struct Target {
    owner: composer::Owner,
    workspace: String,
    tab: String,
}

struct Offer {
    target: Target,
    cells: grid::QuotePlace,
    truncated: bool,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Settling {
        target: Box<Target>,
        due: f64,
    },
    Shown(Box<Offer>),
    /// The annotation editor owns the text. Keep the native highlight until it closes.
    Captured(Box<Target>),
}

enum Event {
    Release(Box<Target>, f64),
    Sampled(grid::QuotePlace, bool),
    Capture,
    Replaced,
    Clear,
}

enum Effect {
    Wake(f64),
    Redraw,
    Forget(Box<Target>),
    ClearHighlight(Box<Target>),
}

fn step(state: &mut State, event: Event) -> Effect {
    let (next, effect) = match (std::mem::take(state), event) {
        (_, Event::Release(target, now)) => {
            let due = now + 0.15;
            (State::Settling { target, due }, Effect::Wake(due))
        }
        (State::Settling { target, .. }, Event::Sampled(cells, truncated)) => (
            State::Shown(Box::new(Offer {
                target: *target,
                cells,
                truncated,
            })),
            Effect::Redraw,
        ),
        (State::Shown(offer), Event::Capture) => (State::Captured(Box::new(offer.target)), Effect::Redraw),
        (State::Shown(offer), Event::Clear) => (State::Idle, Effect::Forget(Box::new(offer.target))),
        (State::Captured(target), Event::Replaced) => (State::Idle, Effect::Forget(target)),
        (State::Captured(target), Event::Clear) => (State::Idle, Effect::ClearHighlight(target)),
        (_, Event::Clear) => (State::Idle, Effect::Redraw),
        (state, _) => (state, Effect::Redraw),
    };
    *state = next;
    effect
}

fn dispatch(app: &mut App, event: Event, tx: &mut Tx) {
    match step(app.kernel.slots.get_mut(&SELECTION), event) {
        Effect::Wake(due) => tx.wake_at(due),
        Effect::Forget(target) => {
            if let Some(tab) = target.tab_mut(app) {
                tab.forget_selection_origin();
            }
        }
        Effect::ClearHighlight(target) => {
            if let Some(tab) = target.tab_mut(app) {
                tab.forget_selection_origin();
                tab.session.select(SelectionOp::Clear);
            }
        }
        Effect::Redraw => {}
    }
}

pub(super) fn changed(app: &mut App, workspace: &str, tab: &str, tx: &mut Tx) {
    // A second drag owns its own highlight even if an earlier draft remains open.
    if let State::Captured(target) = app.kernel.slots.untracked(&SELECTION)
        && target.workspace == workspace
        && target.tab == tab
    {
        dispatch(app, Event::Replaced, tx);
    }
    if !composer::can_offer(app) {
        return;
    }
    let Some(server) = app.selection_server() else { return };
    let Some(session) = app.quote_session() else { return };
    let owner = composer::Owner {
        server: server.clone(),
        session: session.to_owned(),
    };
    let target = Target {
        owner,
        workspace: workspace.to_owned(),
        tab: tab.to_owned(),
    };
    dispatch(app, Event::Release(Box::new(target), tx.clock()), tx);
}

pub(crate) fn shown(app: &App, workspace: &str, tab: &str) -> bool {
    let Some(term) = app.kernel.slots.try_untracked(&TERMINAL) else {
        return false;
    };
    let Some(ws) = term.workspaces.get(workspace) else {
        return false;
    };
    if app.is_story_stage() || app.narrow_terminal_active() {
        return ws.active.as_deref().or_else(|| ws.tabs.first().map(|t| t.id.as_str())) == Some(tab);
    }
    ws.tabs.iter().any(|t| t.id == tab) && app.side_tab_visible(&panel_key(tab))
}

impl Target {
    fn tab<'a>(&self, app: &'a App) -> Option<&'a TerminalTab> {
        if app.selection_server()? != &self.owner.server
            || app.quote_session()? != self.owner.session
            || !shown(app, &self.workspace, &self.tab)
        {
            return None;
        }
        app.terminal_untracked()
            .workspaces
            .get(&self.workspace)?
            .tabs
            .iter()
            .find(|t| t.id == self.tab)
    }

    fn tab_mut<'a>(&self, app: &'a mut App) -> Option<&'a mut TerminalTab> {
        app.terminal_mut()
            .workspaces
            .get_mut(&self.workspace)?
            .tabs
            .iter_mut()
            .find(|t| t.id == self.tab)
    }
}

fn poll(app: &mut App, tx: &mut Tx) -> bool {
    let event = match app.kernel.slots.untracked(&SELECTION) {
        State::Idle => return false,
        State::Settling { due, .. } if tx.clock() + 1e-3 < *due => return false,
        State::Settling { target, .. } => {
            let text = target.tab(app).and_then(|t| t.session.selected_text());
            if let Some(text) = text.filter(|s| !s.trim().is_empty())
                && composer::can_offer(app)
            {
                let truncated = !app.can_quote_terminal_selection(&text);
                let (wk, id) = (target.workspace.clone(), target.tab.clone());
                let cells = super::terminal_tab_mut(app, &wk, &id).and_then(TerminalTab::track_selection);
                cells.map_or(Event::Clear, |cells| Event::Sampled(cells, truncated))
            } else {
                Event::Clear
            }
        }
        State::Shown(offer) => {
            // Ctrl+C on Windows and reset_view can clear the highlight without
            // changing the grid or writing a byte (packages/gui-plugins/src/terminal/quote-machine.ts).
            if offer.target.tab(app).is_some_and(|tab| tab.quote_source().is_some() && tab.session.has_selection())
                && composer::can_offer(app)
            {
                return false;
            }
            Event::Clear
        }
        State::Captured(target) => {
            if app
                .kernel
                .slots
                .untracked(&crate::quote::QUOTE)
                .composer
                .states()
                .iter()
                .any(|s| s.visible(&target.owner.server, &target.owner.session).is_some())
            {
                return false;
            }
            Event::Clear
        }
    };
    dispatch(app, event, tx);
    true
}

fn activate(app: &mut App, anchor: &Anchor, input: ui::Action, tx: &mut Tx) {
    let State::Shown(offer) = app.kernel.slots.untracked(&SELECTION) else {
        return;
    };
    let target = &offer.target;
    let Some(tab) = target.tab(app) else { return };
    if tab.quote_source().is_none() || !composer::can_offer(app) {
        return;
    }
    // Read the same raw cells as Copy before moving focus. A redraw can remove
    // the anchor, but must never replace a captured selection with the next one.
    let Some(text) = tab.session.selected_text() else {
        return;
    };
    let capture = composer::Capture {
        owner: target.owner.clone(),
        source: composer::Source::Terminal {
            workspace: target.workspace.clone(),
            tab: target.tab.clone(),
        },
        text,
        marks: Vec::new(),
        anchor: Some(anchor.clone()),
    };
    let truncated = offer.truncated;
    if composer::activate(app, capture, truncated, input, tx) {
        dispatch(app, Event::Capture, tx);
    }
}

fn view(app: &App, cx: &mut Cx<App>) -> Option<El> {
    let State::Shown(offer) = app.kernel.slots.get(&SELECTION) else {
        return None;
    };
    if !composer::can_offer(app) {
        return None;
    }
    offer.target.tab(app)?.quote_source()?;
    let cells = &offer.cells;
    let pane = cx.window_layout(cells.bounds)?;
    let [x, y, cw, ch] = cx.window_layout(cells.origin)?;
    let mut rects: Vec<_> = cells
        .boxes
        .iter()
        .map(|[l, t, w, h]| [x + l * cw, y + t * ch, w * cw, h * ch])
        .collect();
    let preferred = if cells.single { ui::Side::Above } else { ui::Side::Below };
    let layout = composer::placement(cx, pane, &rects, preferred, None)?;
    let size = cx.layout_size(ui::KEY);
    for r in &mut rects {
        r[0] -= x;
        r[1] -= y;
    }
    let anchor = Anchor {
        bounds: Bounds::Element(cells.bounds.to_owned()),
        path: cells.origin.to_owned(),
        rects,
        short: cells.single,
        backward: false,
    };
    let cfg = ui::Row {
        phase: if offer.truncated {
            ui::Phase::TooLong
        } else {
            ui::Phase::Offer
        },
        delivery: app.selection_delivery(composer::Kind::Quote),
        alt: app.selection_alt(),
        spellcheck: false,
        source: "",
    };
    let act = Rc::new(move |s: &mut App, input, tx: &mut Tx| activate(s, &anchor, input, tx));
    let p = crate::palette::pal(app.dark(cx));
    Some(
        ui::row(&p, layout, cfg, act, |el, _| el, None).on_any_press(move |s: &mut App, _, at, tx| {
            if composer::outside(size, at) {
                dispatch(s, Event::Clear, tx);
            }
        }),
    )
}

pub(super) fn register(builder: &mut KernelBuilder<App>) {
    builder.register_slot(&SELECTION);
    builder.register_overlay(
        OverlayRegistration::<App>::new("overlay.terminal_selection")
            .with_render(crate::overlays::layer::FLOATING_CHROME, |s, cx| {
                view(s, cx).into_iter().collect()
            }),
    );
    builder.register_escape_layer(
        EscapeLayer::<App>::new(
            "escape.terminal_selection",
            crate::overlays::escape_band::CHROME,
            |s| matches!(s.kernel.slots.get(&SELECTION), State::Settling { .. } | State::Shown(_)),
            |s, _, tx| dispatch(s, Event::Clear, tx),
        )
        .after("escape.selection_composer"),
    );
    builder
        .schedule(crate::tick::stage::REACT_PANELS, "terminal.selection", |s, _, tx| {
            poll(s, tx)
        })
        .after("terminal.poll");
}
