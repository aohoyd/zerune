use crate::App;
use rune::Tx;

pub(crate) fn chat(app: &mut App, tx: &mut Tx) -> bool {
    // Review handles the same binding with the document that owns the keys.
    // A visible, unfocused diff may still have a cursor from an earlier visit.
    if !app.composer.focused
        && (tx.text_focused()
            || app
                .kernel
                .slots
                .untracked(&crate::panels::SIDE)
                .focus
                .is_focused())
    {
        return false;
    }
    open(app, tx, None)
}

pub(crate) fn open(app: &mut App, tx: &mut Tx, review: Option<(String, Option<u32>)>) -> bool {
    if !app.can_open_in()
        || app.active_session_id().is_none()
        || app.composer.is_composing()
        || app.settings_open()
        || crate::keys::covers_input(app)
    {
        return false;
    }
    if !tx.key_repeat() {
        super::editor::open_session(app, review);
        tx.instant();
    }
    true
}
