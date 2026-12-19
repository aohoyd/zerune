//! Use the focus owner from packages/desktop/apps/desktop/src/shell/panels/focus.rs.
//! The route generation also distinguishes subchats sharing their parent's panel tabs.

use opencode_kernel::{CommandEntry, KernelBuilder, Slot};
use opencode_ui::keymap::Bind;
use rune::{KeyEvent, Tracked, Tx};

use super::{Maximized, SESSION_PANES, SIDE, SessionPane, menus};
use crate::App;

static STATE: Slot<State> = Slot::new();

pub(super) fn register(builder: &mut KernelBuilder<App>) {
    builder.register_slot(&STATE);
    builder.add_command(
        CommandEntry::<App>::from_key(
            "panel.maximize",
            opencode_i18n::key!("command.panel.maximize"),
            crate::commands::order::MAXIMIZE_PANEL,
            toggle,
        )
        .bind_id(Bind::MaximizePanel.id())
        .when(available),
    );
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Normal,
    Maximized {
        route: u64,
        target: Maximized,
    },
}

enum Event {
    Toggle { route: u64, focused: Maximized },
    Restore,
}

fn step(state: &mut State, event: Event) -> bool {
    let next = match (*state, event) {
        (_, Event::Restore) => State::Normal,
        (State::Maximized { route, .. }, Event::Toggle { route: current, .. })
            if route == current =>
        {
            State::Normal
        }
        (_, Event::Toggle { route, focused }) => State::Maximized {
            route,
            target: focused,
        },
    };
    let changed = *state != next;
    *state = next;
    changed
}

fn available(s: &App) -> bool {
    s.active_session_id().is_some() && !s.narrow() && !s.settings_open()
}

pub(crate) fn target(s: &App) -> Option<Maximized> {
    let State::Maximized { route, target } = *s.kernel.slots.get(&STATE) else {
        return None;
    };
    (route == Tracked::version(&s.route) && available(s)).then_some(target)
}

// A child such as a diff row can consume a press without taking keyboard focus.
// Resolve its containing pane on press, never from the pointer position at key time.
fn pane_within(mut contains: impl FnMut(&str) -> bool) -> Option<SessionPane> {
    SESSION_PANES
        .into_iter()
        .find(|&pane| contains(menus::pane_scope_key(pane)))
}

fn focus(s: &mut App, pane: SessionPane) -> bool {
    let side = s.kernel.slots.untracked(&SIDE);
    if side.focus.is_focused() && side.active_pane_focus == pane {
        return false;
    }
    let side = s.kernel.slots.get_mut(&SIDE);
    side.focus.press();
    side.active_pane_focus = pane;
    super::PanelsHost::set_composer_focused(s, false);
    true
}

pub(crate) fn press(s: &mut App, tx: &Tx) -> bool {
    available(s) && pane_within(|key| tx.is_hovered(key)).is_some_and(|pane| focus(s, pane))
}

fn toggle(s: &mut App, tx: &mut Tx) {
    if !available(s) {
        return;
    }
    let side = s.kernel.slots.untracked(&SIDE);
    let focused = if let Some(current) = target(s) {
        current
    } else if let Some(pane) = pane_within(|key| tx.focus_within(key))
        .or_else(|| side.focus.is_focused().then_some(side.active_pane_focus))
    {
        let pane = Maximized::resolve_pane(s, pane);
        focus(s, pane);
        Maximized::Pane(pane)
    } else {
        Maximized::Chat
    };
    let event = Event::Toggle {
        route: Tracked::version(&s.route),
        focused,
    };
    if step(s.kernel.slots.get_mut(&STATE), event) {
        tx.instant();
    }
}

// Preview precedes the composer's Escape handler and terminal/browser key forwarding.
// Let packages/desktop/apps/desktop/src/shell/input/key_sequence.rs consume a prefix
// before dispatching the shortcut through run or on_key_from_leader.
pub(crate) fn key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !Bind::MaximizePanel.matches_tx(ev, tx)
        || !available(s)
        || crate::key_sequence::prefix_pending(s)
        || crate::keys::covers_input(s)
        || s.kernel.slots.untracked(&SIDE).menu.is_open()
        || s.composer.is_composing()
    {
        return false;
    }
    if !tx.key_repeat() {
        toggle(s, tx);
    }
    true
}

// Exit when the target closes or a command explicitly moves focus to a hidden pane.
// Read the last resolved strip without waking panel providers on each frame.
pub(super) fn reconcile(s: &mut App) -> bool {
    if *s.kernel.slots.untracked(&STATE) == State::Normal {
        return false;
    }
    let side = s.kernel.slots.untracked(&SIDE);
    let keep = match target(s) {
        None => false,
        Some(Maximized::Chat) => !side.focus.is_focused(),
        Some(Maximized::Pane(pane)) => {
            let open = if pane == SessionPane::Bottom {
                s.bottom_open()
            } else {
                s.side_open()
            };
            open && !s.composer.focused
                && (!side.focus.is_focused() || side.active_pane_focus == pane)
                && super::peek_resolved_side_region(side).is_none_or(|reg| {
                    let has = |p| {
                        reg.strip.iter().any(|e| e.pane == p && !e.tab.hidden)
                            || side
                                .adding
                                .iter()
                                .any(|n| n.session_id == reg.session_id && n.pane == p)
                    };
                    has(pane) || (pane == SessionPane::Side && !has(SessionPane::Split))
                })
        }
    };
    !keep && step(s.kernel.slots.get_mut(&STATE), Event::Restore)
}

pub(crate) fn chat_hidden(s: &App) -> bool {
    matches!(target(s), Some(Maximized::Pane(_)))
}

// packages/desktop/features/find/src/lib.rs reveals the timeline before focusing Find.
pub(crate) fn reveal_chat(s: &mut App) {
    if chat_hidden(s) {
        step(s.kernel.slots.get_mut(&STATE), Event::Restore);
    }
}

// Keep the timeline mounted at its normal width so restoring preserves its scroll anchor.
// Absolute positioning removes it from the row without moving its keyed descendants.
pub(crate) fn chat(s: &App, content: rune::El, window: f32) -> rune::El {
    if !chat_hidden(s) {
        return content;
    }
    let width = if s.side_open() {
        s.chat_width(window) + 16.0
    } else {
        window - s.sidebar_shown_w()
    };
    content
        .absolute(0.0, 0.0)
        .w(width.max(0.0))
        .opacity(0.0)
        .inert()
        .a11y_hidden()
}
