//! The independent Plan toggle in the agent picker.
use super::{Item, Kind, PickerHost};
use opencode_ui::palette::Pal;
use rune::El;

pub const AGENT: &str = "plan";
pub const KEY: &str = "toggle/plan";

fn label() -> &'static str {
    opencode_i18n::t!("rune.composer.access.plan")
}

pub fn item() -> Item {
    Item::new(KEY, label())
}

/// packages/app/src/composer/commands.tsx moves through agents. The combined
/// menu also contains access controls whose keys are never agent IDs.
pub(super) fn cycle_agent(host: &mut impl PickerHost, backwards: bool) {
    if host.picker_local_mode().is_some() {
        host.picker_mode_choose(KEY);
        return;
    }
    let agents = &host.pickers().catalog.agents;
    if agents.is_empty() { return; }
    let current = host.selection().agent;
    let at = agents.iter().position(|agent| *agent == current);
    let next = opencode_ui::popover::cycle(agents.len(), at, if backwards { -1 } else { 1 });
    let agent = agents[next].clone();
    host.apply_selection_for(Kind::Agent, &agent);
}

pub fn checked(key: &str, agent: &str) -> bool {
    is_toggle(key) && agent == AGENT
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
        .build(&opencode_ui::palette::kit(p))
}
