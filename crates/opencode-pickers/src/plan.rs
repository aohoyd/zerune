//! The independent Plan toggle in the agent picker.
use super::{Item, PickerHost, Pickers};
use crate::palette::Pal;
use rune::{El, Tx};

pub const AGENT: &str = "plan";
pub const KEY: &str = "toggle/plan";

fn label() -> &'static str {
    opencode_i18n::t!("rune.composer.access.plan")
}

pub fn item() -> Item {
    Item::new(KEY, label())
}

pub fn checked(key: &str, agent: &str) -> bool {
    is_toggle(key) && agent == AGENT
}

pub(super) fn remember(pickers: &mut Pickers, scope: &str, from: &str, to: &str) {
    if to == AGENT {
        pickers.previous_agent.insert(scope.into(), from.into());
    }
}

pub(super) fn is_toggle(key: &str) -> bool {
    key == KEY
}

pub(super) fn switch<S: PickerHost>(host: &S, p: &Pal) -> El {
    rune_kit::Switch::new(host.picker_mode_checked(KEY))
        .web()
        .label(label())
        .hide_label()
        .on_toggle_tx(|host: &mut S, tx| host.choose_picker_tx(KEY, tx))
        .build(crate::palette::kit(p))
}
