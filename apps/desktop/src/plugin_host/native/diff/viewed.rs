//! Viewed is a sibling of the disclosure and patch drag target in each continuous file header.
use crate::{App, review::REVIEW};
use opencode_ui::palette::{Pal, kit};
use rune::El;
use rune::{Tx, row};
use rune_kit::Checkbox;

use super::super::custom_diff::CUSTOM_DIFFS;
use super::gaps::Owner;

pub(in crate::plugin_host::native) fn action(app: &App, owner: Owner<&str>, pal: Pal, file: usize) -> Option<El> {
    let sr = match owner {
        Owner::Session(sid) => app.kernel.slots.get(&REVIEW).sessions.get(sid)?,
        Owner::Custom(id) => &app.kernel.slots.get(&CUSTOM_DIFFS).entries.get(&id)?.review,
    };
    if !sr.git.continuous() {
        return None;
    }
    let fd = sr.display().files().get(file)?;
    if fd.path().starts_with("./") { return None; }
    let path = fd.path().to_owned();
    let enabled = sr.diffs.file_index(&path).is_some() || !fd.hunks.is_empty();
    let checked = enabled && sr.file_viewed(&path);
    let owner = owner.owned();
    let key = format!("review-viewed-{path}");
    let checkbox = Checkbox::new(checked)
        .label(opencode_i18n::t!("rune.review.viewed"))
        .disabled(!enabled)
        .on_toggle_tx(move |app: &mut App, tx: &mut Tx| {
            let target = match &owner {
                Owner::Session(sid) => app.kernel.slots.get_mut(&REVIEW).sessions.get_mut(&**sid),
                Owner::Custom(id) => app.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(id).map(|e| &mut *e.review),
            };
            if let Some(sr) = target {
                sr.toggle_viewed(&path);
                tx.instant();
            }
        })
        .build(&kit(&pal))
        .key(key);
    Some(row().pr(12.).self_stretch().center_y().border_sides([0., 0., 1., 0.], pal.border).child(checkbox))
}
