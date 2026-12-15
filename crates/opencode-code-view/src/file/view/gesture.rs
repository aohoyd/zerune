//! packages/desktop/crates/opencode-code-view/src/file/view.rs estimates a drag by
//! summing heights. A missing measurement counts a wrap as another line. Pick the
//! presented cl{n} row instead, excluding the comment editor below it.

use super::{El, Inner, Tx, build::file_range};
use crate::notes::Handoff;
use rune::{Drag, Phase};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Origin {
    Number,
    Plus,
}

impl<S: 'static> Inner<S> {
    pub(super) fn bind_gesture(&self, el: El, n: u32, origin: Origin) -> El {
        let get = self.get_mut.clone();
        let notes = self.notes.clone();
        let path = self.meta.path.clone();
        let viewer = self.viewer.clone();
        el.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
            tx.instant();
            if d.phase == Phase::Down {
                tx.clear_text_selection();
            }
            if d.phase == Phase::Move {
                let [x, y] = d.window_point();
                let (get, notes, path) = (get.clone(), notes.clone(), path.clone());
                // Skip the inert band of line numbers painted over the gutter hitboxes.
                let pick = rune::Pick::new().interactive(true);
                tx.element_at_in_with(viewer.as_ref(), x, y, pick, move |s: &mut S, hit, tx| {
                    let Some(at) = hit.as_ref().and_then(|h| h.path().rsplit('/')
                        .find_map(|k| k.strip_prefix("cl")?.parse::<u32>().ok())) else { return };
                    let doc = get(s);
                    let before = doc.selection();
                    doc.move_line(at);
                    let after = doc.selection();
                    if origin == Origin::Number && before != after && let Some(notes) = notes {
                        notes.handoff(s, &path, Handoff::Selected(after.map(file_range)), tx);
                    }
                });
                return;
            }
            let doc = get(s);
            if origin == Origin::Plus {
                match d.phase {
                    Phase::Down => doc.press_plus(n),
                    Phase::Up if d.cancelled() => doc.cancel_line(),
                    Phase::Up if doc.plus_origin() == Some(n) => {
                        doc.release_line();
                        if let (Some(notes), Some(range)) = (&notes, doc.selection()) {
                            notes.plus_range(s, &path, file_range(range), tx);
                        }
                    }
                    _ => {}
                }
                return;
            }
            let before = doc.selection();
            let unselect = doc.unselecting();
            let ended = match d.phase {
                Phase::Down => { doc.press_line(n, tx.mods().shift); false }
                Phase::Up if d.cancelled() => { doc.cancel_line(); false }
                Phase::Up => { doc.release_line(); true }
                Phase::Move => unreachable!(),
            };
            let after = doc.selection().map(file_range);
            let Some(notes) = &notes else { return };
            if let (true, Some(line)) = (ended, unselect) {
                return notes.handoff(s, &path, Handoff::Unselected(file_range(line)), tx);
            }
            if before.map(file_range) != after {
                notes.handoff(s, &path, Handoff::Selected(after), tx);
            }
            if ended {
                notes.handoff(s, &path, Handoff::Ended(after), tx);
            }
        })
    }
}
