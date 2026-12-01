//! Native harness controls embedded in the home list and session timeline.
use super::*;
use crate::session::agents;

pub(super) fn start_button(s: &App, p: &Pal) -> Option<El> {
    agents::local(s).then(|| {
        crate::widgets::button("Start local chat", rune_kit::ButtonVariant::Neutral)
            .on_press_tx(|s: &mut App, tx| { agents::choose_folder(s, tx); })
            .build(crate::palette::kit(p))
            .key("new-local-chat")
    })
}

pub(super) fn turn_tail(s: &App, p: &Pal, session: &str, hint: Option<El>) -> Option<El> {
    let children = agents::children(s, p, session);
    if children.is_empty() { hint } else { Some(col().children(hint).children(children)) }
}
