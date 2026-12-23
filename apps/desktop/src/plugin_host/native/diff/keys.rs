//! Review's keys: cycling the changed files and the diff viewer's own keys.

use rune::{KeyEvent, Tx};

use super::state::session_review;
use super::with_review_mut;
use crate::App;

// packages/session-ui/src/v2/components/session-review-v2.tsx uses bare arrows for files.
// That steals split-side navigation, even while chat owns focus. Scope file keys to Review.
pub fn key(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    crate::files::split::ready_module(app).is_some_and(|m| (m.key_diff)(app, ev, tx))
}

pub(crate) fn key_impl(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(handled) = super::super::custom_diff::key(app, ev, tx) { return handled; }
    let stage = app.fixture_run.stage.is_some();
    let visible = if stage {
        app.is_review_active()
    } else {
        !app.narrow() && app.side_tab_visible(crate::review::REVIEW_KEY)
    };
    if !visible {
        return false;
    }
    let Some(sid) = app.active_session_id().map(str::to_owned) else { return false };
    let (review_pane, side_focused, active_pane_focus, covered_by_new_tab) = {
        let side = app.kernel.slots.get(&crate::panels::SIDE);
        let panel_sid = app.panel_session_id();
        let review_pane = panel_sid
            .and_then(|psid| side.sessions.get(psid))
            .map_or(crate::panels::SessionPane::Side, |st| {
                crate::panels::tabs::session_tab_pane(&st.tab_state.tabs, crate::review::REVIEW_KEY)
            });
        let covered = !stage
            && panel_sid.is_some_and(|psid| {
                app.shown_new_tab(psid, review_pane, Some(crate::review::REVIEW_KEY)).is_some()
            });
        (review_pane, side.focus.is_focused(), side.active_pane_focus, covered)
    };
    if covered_by_new_tab {
        return false;
    }
    if app.composer.focused || !side_focused || (!stage && active_pane_focus != review_pane) {
        return false;
    }
    if let Some(result) = super::keyboard::route(app, &sid, super::gaps::Owner::Session(&sid), ev, tx) {
        return result;
    }
    if session_review(app, &sid).is_none() {
        return false;
    }
    let mut handled = false;
    with_review_mut(app, &sid, |sr| {
        handled = sr.display_mut().handle_key(ev, tx, &crate::code_view::DesktopKeys);
    });
    handled
}
