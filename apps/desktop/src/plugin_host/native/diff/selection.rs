//! Keep the viewer's text selection independent of the current Review target.
//! packages/desktop/apps/desktop/src/plugin_host/native/diff/keys.rs hands
//! viewer keys to Rune. Its hunk stops include gaps and projected excerpts,
//! so choose a source hunk before asking Rune to reveal the corresponding line.
use super::super::custom_diff::{CUSTOM_DIFFS, annotations};
use super::gaps::Owner;
use crate::{App, code_view::DiffViewer, review::SessionReview};
use rune::{El, Key, KeyEvent, Tx};
use rune_kit::diff::{DiffLine, DiffMode, DiffRowKind, DiffRowMeta, LineRef, Side};
use std::rc::Rc;

pub(in crate::plugin_host::native) fn focused(app: &App) -> bool {
    if matches!(
        rune::Tracked::untracked(&app.route),
        crate::Route::PullRequests { .. }
    ) {
        return true;
    }
    let side = app.kernel.slots.untracked(&crate::panels::SIDE);
    let pane = app
        .panel_session_id()
        .and_then(|id| side.sessions.get(id))
        .map_or(crate::panels::SessionPane::Side, |st| {
            crate::panels::tabs::session_tab_pane(&st.tab_state.tabs, crate::review::REVIEW_KEY)
        });
    !app.composer.focused
        && side.focus.is_focused()
        && (app.fixture_run.stage.is_some() || side.active_pane_focus == pane)
}

pub(super) fn with_owner(app: &mut App, owner: &Owner<Rc<str>>, pick: impl FnOnce(&mut SessionReview)) {
    match owner {
        Owner::Session(id) => super::with_review_mut(app, id, pick),
        Owner::Custom(id) => {
            if let Some(e) = app
                .kernel
                .slots
                .get_mut(&CUSTOM_DIFFS)
                .entries
                .get_mut(id)
                .filter(|e| e.plugin == "review")
            {
                pick(&mut e.review);
            }
        }
    }
}

pub(in crate::plugin_host::native) fn card(
    card: El,
    owner: Owner<&str>,
    path: &str,
    id: &str,
) -> El {
    let (owner, path, id) = (owner.owned(), path.to_owned(), id.to_owned());
    card.chain_on_background_press(move |app: &mut App, tx: &mut Tx| {
        with_owner(app, &owner, |sr| sr.pick_comment(&path, &id));
        tx.instant();
    })
}

fn scope(owner: &Owner<impl AsRef<str>>) -> String {
    match owner {
        Owner::Session(sid) => format!("review-diff-{}", sid.as_ref()),
        Owner::Custom(id) => format!("custom-diff-{id}"),
    }
}

const CARD: &str = "review-selected-card";

pub(in crate::plugin_host::native) fn mark_card(card: El) -> El {
    card.child(
        rune::el()
            .key(CARD)
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .inert()
            .a11y_hidden(),
    )
}

// Consume the request on the viewer, never on a virtual card that could
// mount much later during a manual scroll. Rune resolves row/mark atomically.
pub(super) fn reveal_card(viewer: El, sr: &SessionReview, owner: Owner<&str>) -> El {
    let Some(request) = sr.target_reveal() else {
        return viewer;
    };
    let owner = owner.owned();
    let version = sr.target_version();
    let generation = sr.document_generation();
    let scope = scope(&owner);
    let anchor = sr.review_card_anchor(&scope);
    let offset = sr.display().scroll_offset();
    let keys = sr.display().keys_rev();
    let mount = rune::el()
        .key(format!("review-reveal-{version}"))
        .pin(Some(0.), Some(0.), None, None)
        .inert()
        .a11y_hidden()
        .on_mount(move |app: &mut App, tx: &mut Tx| {
            with_owner(app, &owner, |sr| {
                if generation == sr.document_generation()
                    && version == sr.target_version()
                    && sr.complete_target_reveal(request)
                    && keys == sr.display().keys_rev()
                    && offset.is_none_or(|y| sr.display().scroll_offset() == Some(y))
                    && let Some((row, at)) = &anchor
                {
                    // Rune resolves reveals before offsets. Mount the virtual
                    // row in this viewer, then place the exact selected card.
                    // A multi-segment row path cannot serve as the ancestor
                    // key for a card nested inside annotation slots.
                    tx.scroll_into_view_in(&scope, row);
                    tx.scroll_key_to(format!("{scope}/{CARD}"), *at);
                    tx.instant();
                }
            });
        });
    viewer.child(mount)
}

pub(super) fn line(meta: DiffRowMeta, preferred: Side) -> Option<LineRef> {
    let old = meta.old_line.map(|n| LineRef::new(Side::Old, n));
    let new = meta.new_line.map(|n| LineRef::new(Side::New, n));
    if preferred == Side::Old {
        old.or(new)
    } else {
        new.or(old)
    }
}

pub(in crate::plugin_host::native) fn choose_side(app: &mut App, owner: Owner<&str>) {
    with_owner(app, &owner.owned(), SessionReview::choose_cursor_side);
}

pub(in crate::plugin_host::native) fn commit_range(
    app: &mut App, owner: Owner<&str>, path: &str,
    range: crate::code_view::notes::LineRange, backward: bool,
) {
    with_owner(app, &owner.owned(), |sr| {
        let Some(file) = sr.display().file_index(path) else { return };
        let start = LineRef::new(range.side.unwrap_or(Side::New), range.start);
        let end = LineRef::new(range.anchor_side(), range.end);
        let at = if backward { start } else { end };
        sr.pick_file(path);
        let doc = sr.display_mut();
        doc.state.set_cursor(Some(DiffLine { file, at }));
        doc.state.set_selection(Some(rune_kit::diff::LineRange { file, start, end }));
        sr.choose_cursor_side();
    });
}

pub(super) fn cursor_key(sr: &mut SessionReview, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !sr.display_mut().state.key(ev, tx) {
        return false;
    }
    if matches!(ev.key, Key::Left | Key::Right) {
        sr.choose_cursor_side();
    } else {
        // A hunk jump onto a one-sided line necessarily called set_cursor
        // with that side. Restore the preference at the next two-sided row.
        let doc = sr.display();
        let preferred = sr.preferred_cursor_side();
        if doc.mode() == DiffMode::Split
            && let Some(cursor) = doc.cursor()
            && cursor.at.side != preferred
            && doc.single_column(cursor.file).is_none()
            && let Some(row) = doc.row_of_line(cursor.file, cursor.at.side, cursor.at.line)
            && let Some(at) = doc.row_meta(row).and_then(|m| line(m, preferred))
            && at.side == preferred
        {
            let doc = sr.display_mut();
            doc.state.set_cursor(Some(DiffLine {
                file: cursor.file,
                at,
            }));
            if ev.mods.shift
                && let Some(mut range) = doc.selection()
            {
                if range.start == cursor.at {
                    range.start = at;
                }
                range.end = at;
                doc.state.set_selection(Some(range));
            }
        }
    }
    tx.instant();
    true
}

pub(in crate::plugin_host::native) fn viewer(
    viewer: DiffViewer<App>,
    owner: Owner<&str>,
) -> DiffViewer<App> {
    let owner = owner.owned();
    viewer.decorate_row(move |app, p, meta, row| {
        if meta.kind != DiffRowKind::Line {
            return row;
        }
        let Some(sr) = super::continuous::review(app, &owner) else {
            return row;
        };
        let owner = owner.clone();
        let generation = sr.document_generation();
        let rev = sr.display().keys_rev();
        let click = move |app: &mut App, tx: &mut Tx, side: Side| {
            if tx.mods() != rune::Mods::default() {
                return;
            }
            let Some(at) = line(meta, side) else { return };
            with_owner(app, &owner, |sr| {
                if generation != sr.document_generation() || rev != sr.display().keys_rev() {
                    return;
                }
                let Some(file) = sr.display().files().get(meta.file) else {
                    return;
                };
                if let Some((source, i)) = sr.source_hunk(file.path(), at) {
                    sr.pick_hunk(source, i);
                } else {
                    let path = file.path().to_owned();
                    sr.pick_file(&path);
                }
                // Keep the hunk for context actions and the clicked line for c.
                let state = &mut sr.display_mut().state;
                state.set_selection(None);
                state.set_cursor(Some(DiffLine { file: meta.file, at }));
                sr.choose_cursor_side();
                tx.instant();
            });
        };
        annotations::decorate_selection(app, p, sr, meta, row, click)
    })
}

fn anchor(sr: &SessionReview) -> Option<(usize, usize, usize)> {
    let (source, hunk) = sr.selected_source_hunk()?;
    let files = sr.display().files();
    let path = sr.selected_path()?;
    let file = if files.get(source).is_some_and(|f| f.path() == path) {
        source
    } else {
        files.iter().position(|f| f.path() == path)?
    };
    let (row, _) = sr.projected_hunk(file, source, hunk)?;
    Some((row, source, hunk))
}

fn adjacent(
    sr: &SessionReview,
    forward: bool,
    top: usize,
) -> Option<(usize, usize, usize, DiffLine)> {
    let doc = sr.display();
    let anchor = anchor(sr);
    let cursor = doc.cursor().and_then(|c| doc.row_of_line(c.file, c.at.side, c.at.line));
    let from = anchor.map_or_else(|| cursor.unwrap_or(top), |a| a.0);
    let first = doc.row_meta(from)?.file;
    let sources = sr.diffs.files();
    let mut by_path = None;
    let mut files = if forward {
        first..doc.files().len()
    } else {
        0..first + 1
    };
    while let Some(file) = if forward {
        files.next()
    } else {
        files.next_back()
    } {
        if doc.only().is_some_and(|only| only != file) {
            break;
        }
        if doc.collapsed(file) {
            continue;
        }
        let path = doc.files()[file].path();
        let source = if let Some((_, source, _)) = anchor.filter(|_| file == first) {
            source
        } else if sources.get(file).is_some_and(|f| f.path() == path) {
            file
        } else {
            // Only reordered or filtered documents need a lookup table.
            let lookup = by_path.get_or_insert_with(|| {
                sources
                    .iter()
                    .enumerate()
                    .map(|(i, f)| (f.path(), i))
                    .collect::<std::collections::HashMap<_, _>>()
            });
            let Some(&source) = lookup.get(path) else {
                continue;
            };
            source
        };
        let mut hunks = 0..sources[source].hunks.len();
        if let Some((_, _, current)) = anchor.filter(|_| file == first) {
            if forward {
                hunks.start = current + 1;
            } else {
                hunks.end = current;
            }
        }
        while let Some(index) = if forward {
            hunks.next()
        } else {
            hunks.next_back()
        } {
            let Some((row, at)) = sr.projected_hunk(file, source, index) else {
                continue;
            };
            if (forward && row > from) || (!forward && row < from) {
                return Some((source, index, row, DiffLine { file, at }));
            }
        }
    }
    None
}

pub(super) fn jump(sr: &mut SessionReview, owner: Owner<&str>, forward: bool, tx: &mut Tx) -> bool {
    let scope = scope(&owner);
    let doc = sr.display();
    let visible = doc.visible_rows();
    let mut top = visible.start;
    if doc.sticky_file().is_some() {
        top = sr
            .reading_position(scope.clone())
            .and_then(|pos| pos.line_row(doc))
            .unwrap_or_else(|| {
                let inset =
                    (opencode_code_view::HEADER_H / opencode_code_view::LINE_H).ceil() as usize;
                (top + inset).min(doc.row_count().saturating_sub(1))
            });
    }
    let Some((source, index, row, mut dest)) = adjacent(sr, forward, top) else {
        return false;
    };
    {
        let preferred = if doc.mode() == DiffMode::Split {
            doc.single_column(dest.file)
                .unwrap_or_else(|| sr.preferred_cursor_side())
        } else {
            Side::New
        };
        if let Some(at) = doc.row_meta(row).and_then(|m| line(m, preferred)) {
            dest.at = at;
        }
        sr.display_mut().state.set_cursor(Some(dest));
    }
    sr.display_mut().state.set_selection(None);
    sr.pick_hunk(source, index);
    if (row < top || row + 1 >= visible.end)
        && let Some(meta) = sr.display().row_meta(row)
    {
        sr.reveal_review_row(&scope, meta, tx);
    }
    tx.instant();
    true
}
