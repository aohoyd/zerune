//! Native harness controls embedded in the home list.
use super::*;
use crate::session::agents;

pub(super) fn start_button(s: &App, p: &Pal) -> Option<El> {
    agents::local(s).then(|| {
        crate::widgets::button("Start local chat", rune_kit::ButtonVariant::Neutral)
            .on_press(|s: &mut App, tx: &mut rune::Tx| { agents::choose_folder(s, tx); })
            .build(&crate::palette::kit(p))
            .key("new-local-chat")
    })
}
