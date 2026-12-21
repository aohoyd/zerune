//! Keep direct OpenCode shell execution separate from a draft terminal.
use super::{active, review_ready};
use crate::{
    App,
    add_menu::{ADD_MENU, Item},
    status_toast,
};
use opencode_i18n::t;

pub(crate) fn can_run_direct(app: &App) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if !crate::session::agents::supports_direct_shell(app) {
        return false;
    }
    app.has_composer() && !active(app) && app.queue_editing().is_none()
}

pub(crate) fn can_enter(app: &App) -> bool {
    can_run_direct(app) && !app.kernel.slots.get(&ADD_MENU).shell()
}

pub(crate) fn can_toggle(app: &App) -> bool {
    if app.kernel.slots.get(&ADD_MENU).shell() {
        app.has_composer()
    } else {
        can_run_direct(app)
    }
}

pub(crate) fn menu_items(app: &App) -> Vec<Item> {
    let mut items = Item::ALL.to_vec();
    if can_run_direct(app) {
        items.push(Item::Shell);
    }
    items
}

pub(crate) fn allow_direct(app: &mut App) -> bool {
    if can_run_direct(app) {
        return true;
    }
    status_toast::fail(
        app,
        t!("rune.inlineTerminal.direct"),
        t!("rune.inlineTerminal.onlyOpenCode"),
    );
    false
}

pub(crate) fn blocks_submit(app: &App) -> bool {
    active(app) || !review_ready(app)
}

// packages/app/src/composer/submit.ts runs shell mode directly. Never give a
// restored shell draft to a local agent or queue it as a model message.
pub(crate) fn submit_direct(app: &mut App, send: impl FnOnce(&mut App)) -> bool {
    if !app.kernel.slots.get(&ADD_MENU).shell() {
        return false;
    }
    app.record_sent(send);
    true
}
