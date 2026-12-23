// Follow packages/app/src/runtime/plugin/closed-tabs.ts focus ownership. A
// directional move never creates a tab or changes stored panel visibility.
use super::{SIDE, SessionPane};
use crate::{App, keymap::Bind};
use rune::{KeyEvent, Tx};

pub(crate) fn move_focus(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let returning = Bind::ReviewFocusChat.matches_tx(ev, tx);
    if !(returning || Bind::ReviewFocusPanel.matches_tx(ev, tx))
        || app.narrow()
        || !super::panes_shown(app).0
        || app.composer.is_composing()
        || crate::keys::yields_to_layout_text(ev, tx)
        || app.settings_open()
        || app.kernel.overlays.top().is_some()
    {
        return false;
    }
    let side = app.kernel.slots.untracked(&SIDE);
    let inside = side.focus.is_focused() && side.active_pane_focus != SessionPane::Bottom;
    if returning {
        if !inside {
            // Shift+Tab can leave the panel on a timeline control such as Copy.
            return !tx.text_focused()
                && (tx.focused() == Some("timeline") || tx.focus_within("timeline"))
                && !app.dock_shown()
                && !crate::location_missing::replaces_composer(app)
                && app.focus_composer(tx);
        }
        if !app.focus_composer(tx) {
            super::blur_side_focus(app);
            tx.focus("timeline", true);
        }
        return true;
    }
    if side.focus.is_focused() || (tx.text_focused() && !app.composer.focused) {
        return false;
    }
    let pane = if side.active_pane_focus == SessionPane::Split
        && app.pane_shown_tab(SessionPane::Split).is_some()
    {
        SessionPane::Split
    } else {
        SessionPane::Side
    };
    app.composer.focused = false;
    let side = app.kernel.slots.get_mut(&SIDE);
    side.active_pane_focus = pane;
    side.focus.focus();
    // Review's native cursor takes keys at window level, with no focused child.
    if matches!(app.pane_shown_tab(pane).as_deref(), Some(crate::review::REVIEW_KEY | crate::surfaces::plan_review::TAB)) {
        tx.blur();
    } else {
        tx.focus_when_shown("side-panel", true);
    }
    tx.instant();
    true
}
