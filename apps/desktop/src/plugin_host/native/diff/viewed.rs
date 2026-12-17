//! Viewed is a sibling of the disclosure and patch drag target in each continuous file header.
use crate::{App, review::REVIEW};
use opencode_ui::palette::{Pal, kit};
use rune::El;
use rune::{Tx, row};
use rune_kit::Checkbox;

pub(in crate::plugin_host::native) fn action(app: &App, sid: &str, pal: Pal, file: usize) -> Option<El> {
    let sr = app.kernel.slots.get(&REVIEW).sessions.get(sid)?;
    if !sr.git.continuous() {
        return None;
    }
    let fd = sr.display().files().get(file)?;
    if fd.path().starts_with("./") { return None; }
    let path = fd.path().to_owned();
    let enabled = sr.diffs.file_index(&path).is_some() || !fd.hunks.is_empty();
    let checked = enabled && sr.file_viewed(&path);
    let owner = sid.to_owned();
    let key = format!("review-viewed-{path}");
    let checkbox = Checkbox::new(checked)
        .label(opencode_i18n::t!("rune.review.viewed"))
        .disabled(!enabled)
        .on_toggle_tx(move |app: &mut App, tx: &mut Tx| {
            if let Some(sr) = app.kernel.slots.get_mut(&REVIEW).sessions.get_mut(&owner) {
                sr.toggle_viewed(&path);
                tx.instant();
            }
        })
        .build(&kit(&pal))
        .key(key);
    Some(row().pr(12.).self_stretch().center_y().border_sides([0., 0., 1., 0.], pal.border).child(checkbox))
}
