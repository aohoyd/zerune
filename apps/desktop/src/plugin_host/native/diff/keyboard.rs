//! Keyboard actions on the displayed comparison. The plugin owns the file
//! inventory and discussions, while Rune owns selection and cursor movement.
use super::{companion, continuous, gaps::Owner, selection};
use crate::{
    App,
    code_view::notes::{LineRange, diff_range},
    review::SessionReview,
};
use opencode_ui::keymap::{
    self,
    Bind::{self, *},
    Section,
};
use rune::{Key, KeyEvent, Tx};
use rune_kit::diff::{DiffLine, Side};
use rune_psychoscript::Data;
use std::collections::BTreeMap;

mod annotation;

pub(super) const SIGNAL: &str = "Diff.ReviewKey";

pub(in crate::plugin_host) fn leave_filter(app: &mut App, plugin: &str, index: usize, tx: &mut Tx) {
    crate::plugin_host::editors::get_mut(app, plugin, index).focused = false;
    tx.blur();
    tx.instant();
}

pub(crate) fn review_keys_active(app: &App) -> bool {
    selection::focused(app)
        && !crate::plugin_host::field_focused(app)
        && if matches!(&*app.route, crate::Route::PullRequests { .. }) {
            crate::plugin_host::services::store::request_changes_visible(app)
        } else {
            app.is_review_active()
        }
}

fn bindings() -> impl Iterator<Item = &'static keymap::Binding> {
    keymap::all()
        .iter()
        .filter(|b| b.section == Section::Review)
}

fn current(sr: &SessionReview) -> Option<&str> {
    let doc = sr.display();
    sr.selected_path()
        .filter(|p| {
            doc.file_index(p)
                .is_some_and(|i| doc.only().is_none_or(|f| f == i))
        })
        .or_else(|| {
            doc.files()
                .get(doc.only().unwrap_or_else(|| doc.visible_file()))
                .map(|f| f.path())
        })
        .or(sr.active_path.as_deref())
}

// A hosted diff may not exist on disk. Send the exact displayed bytes to
// the request owner, who can attach them with the original PR/MR link.
fn patch_excerpt(
    sr: &SessionReview,
    path: &str,
    range: LineRange,
    hunk: Option<usize>,
) -> Option<String> {
    use crate::plugin_host::services::comments::reviews::local::{MAX_EXCERPT, MAX_LINES};
    let (first, last) = range.ordered();
    let mut text = String::new();
    if let Some(h) = hunk {
        let i = sr.diffs.file_index(path)?;
        let lines = &sr.diffs.files().get(i)?.hunks.get(h)?.lines;
        if lines.len() > MAX_LINES as usize {
            return None;
        }
        for line in lines {
            if text.len() + line.text.len() + 2 > MAX_EXCERPT {
                return None;
            }
            text.push(companion::prefix(line));
            text.push_str(&line.text);
            text.push('\n');
        }
    } else {
        if range.crosses_sides() || last - first >= MAX_LINES {
            return None;
        }
        let doc = sr.display();
        let file = doc.file_index(path)?;
        for n in first..=last {
            let line = doc.side_line(file, range.anchor_side(), n)?;
            if text.len() + line.len() + 1 > MAX_EXCERPT {
                return None;
            }
            if n > first {
                text.push('\n');
            }
            text.push_str(line);
        }
    }
    Some(text)
}

fn send(
    app: &mut App,
    sid: &str,
    owner: Owner<&str>,
    bind: Bind,
    range: Option<(&str, LineRange)>,
    tx: &mut Tx,
) {
    use crate::plugin_host::{requests, runtime};
    let Some(i) = app
        .plugins
        .list
        .iter()
        .position(|p| p.half.is_builtin("review"))
    else {
        return;
    };
    let id = match owner {
        Owner::Session(_) => 0,
        Owner::Custom(id) => id,
    };
    let action = bind.id().trim_start_matches("review.keys.");
    let mut fields = BTreeMap::from([
        ("owner".into(), Data::String(sid.into())),
        ("document".into(), Data::Integer(id as i64)),
        ("action".into(), Data::String(action.into())),
    ]);
    if bind == ReviewHelp {
        let keys = bindings()
            .map(|b| {
                let label = match keymap::overrides::bindings(b.id) {
                    Some(keys) => keys
                        .sequences()
                        .iter()
                        .map(|seq| keymap::sequence::label(seq.chords()))
                        .collect::<Vec<_>>(),
                    None => b
                        .keybind
                        .chords()
                        .iter()
                        .map(|&chord| keymap::label(chord))
                        .collect(),
                }
                .join(" / ");
                Data::String(format!(
                    "{}    {}",
                    if label.is_empty() { "—" } else { &label },
                    b.title()
                ))
            })
            .collect();
        fields.insert("keys".into(), Data::List(keys));
    }
    if let Some(sr) = continuous::review(app, &owner.owned()) {
        if bind == ReviewAttach
            && let Some((path, range)) = range
        {
            let hunk = sr
                .selected_source_hunk()
                .filter(|_| sr.selected_comment().is_none())
                .map(|(_, i)| i);
            let Some(text) = patch_excerpt(sr, path, range, hunk) else {
                crate::status_toast::fail(
                    app,
                    opencode_i18n::t!("rune.review.keys.attach"),
                    opencode_i18n::t!("session.quote.tooLong"),
                );
                return;
            };
            fields.insert("excerpt".into(), Data::String(text));
        }
        if let Some(path) = current(sr) {
            fields.insert("path".into(), Data::String(path.into()));
        }
        if matches!(bind, ReviewViewed | ReviewNextUnread | ReviewPrevUnread) {
            fields.insert(
                "viewed".into(),
                Data::List(sr.viewed_paths().map(|s| Data::String(s.into())).collect()),
            );
        }
    }
    if let Some((path, range)) = range {
        let (first, last) = range.ordered();
        let side = if range.anchor_side() == Side::Old {
            "old"
        } else {
            "new"
        };
        fields.insert(
            "range".into(),
            Data::Map(BTreeMap::from([
                ("path".into(), Data::String(path.into())),
                ("side".into(), Data::String(side.into())),
                ("first".into(), Data::Integer(first.into())),
                ("last".into(), Data::Integer(last.into())),
            ])),
        );
    }
    if runtime::lifecycle::fire_named(app, i, SIGNAL, Data::Map(fields)) {
        requests::carry_out(app, tx);
    }
    tx.instant();
}

// packages/desktop/features/annotations/src/line_comments/host.rs opens an
// inline draft on SelectionEnded. That moves the reader to the last line of
// a hunk, which can be several screens away from the keyboard cursor.
pub(in crate::plugin_host::native) fn offer_comment(
    app: &mut App,
    sid: &str,
    path: &str,
    range: LineRange,
    at: rune_kit::diff::LineRef,
    hunk: Option<usize>,
    tx: &mut Tx,
) {
    use crate::{
        line_comments::{Spot, Surface},
        quote::comment::{Anchor, Bounds},
    };
    use opencode_feature_annotations::line_comments::selection::{
        Event, ReviewExcerpt, offer_review,
    };
    let Some(sr) = super::session_review(app, sid) else {
        return;
    };
    let Some(row) = sr.review_comment_row(path, Some(at)) else {
        return;
    };
    let scope = format!("review-diff-{sid}");
    let anchor = Anchor {
        bounds: Bounds::Element(scope),
        path: row,
        rects: Vec::new(),
        short: false,
        backward: false,
    };
    let spot = Spot {
        server: app.comment_server_for_session(sid),
        session: sid.into(),
        surface: Surface::Review,
        path: path.into(),
    };
    // A blank submit quotes the whole patch. The saved comment still has
    // one provider-compatible side, even for a replacement hunk.
    let excerpt = match hunk {
        Some(_) => ReviewExcerpt::Patch(patch_excerpt(sr, path, range, hunk)),
        None => ReviewExcerpt::Lines,
    };
    if let Some(offer) = offer_review(app, spot, range, anchor, excerpt) {
        crate::line_comments::split::selection_dispatch(app, Event::Show(offer), tx);
        tx.instant();
    }
}

fn annotate(app: &mut App, sid: &str, owner: Owner<&str>, action: Bind, tx: &mut Tx) {
    use opencode_feature_annotations::line_comments::selection::{attach_review_text, edit_review};
    if matches!(owner, Owner::Session(_))
        && match action {
            ReviewComment => edit_review(app, sid, tx),
            ReviewAttach => attach_review_text(app, sid, tx),
            _ => false,
        }
    {
        return;
    }
    let Some(sr) = continuous::review(app, &owner.owned()) else {
        return;
    };
    let (path, range, hunk) = if action == ReviewCommentContext {
        if sr.selected_comment().is_some() {
            return annotation::follow_up(app, sid, owner, tx);
        }
        let Some(target) = annotation::context_hunk(sr) else {
            return annotation::file(app, sid, owner, tx);
        };
        target
    } else {
        let Some(target) = annotation::target(sr, action == ReviewAttach) else {
            return;
        };
        target
    };
    match owner {
        Owner::Session(_) if action != ReviewAttach => {
            let at = super::session_review(app, sid)
                .and_then(|sr| {
                    let doc = sr.display();
                    let c = doc.cursor()?;
                    (doc.files().get(c.file)?.path() == path
                        && (hunk.is_some() || range.contains(c.at.line, Some(c.at.side))))
                    .then_some(c.at)
                })
                .unwrap_or_else(|| rune_kit::diff::LineRef::new(range.anchor_side(), range.end));
            offer_comment(app, sid, &path, range, at, hunk, tx);
            edit_review(app, sid, tx);
        }
        Owner::Session(_) => match hunk {
            Some(i) => companion::attach_hunk(app, sid, &path, i, tx),
            None => companion::attach_range(app, sid, &path, range, tx),
        },
        #[cfg(not(target_arch = "wasm32"))]
        Owner::Custom(id)
            if action == ReviewAttach && super::turns::attach(app, id, &path, range, tx) => {}
        Owner::Custom(_) => {
            if action == ReviewAttach && sid != "board" {
                send(app, sid, owner, ReviewAttach, Some((&path, range)), tx);
            } else if action != ReviewAttach && !range.crosses_sides() {
                send(app, sid, owner, ReviewComment, Some((&path, range)), tx);
            }
        }
    }
}

// A card can be selected without a cursor, or in a different file.
fn comment_anchor(sr: &SessionReview) -> Option<DiffLine> {
    let (side, _, line) = sr.selected_range()?;
    Some(DiffLine {
        file: sr.display().file_index(sr.selected_path()?)?,
        at: rune_kit::diff::LineRef::new(side, line),
    })
}

fn line_key(sr: &mut SessionReview, action: Bind, tx: &mut Tx) {
    let extending = sr.extending_range();
    if action == ReviewClear {
        sr.display_mut().state.set_selection(None);
        sr.clear_target();
        return;
    }
    if let Some(anchor) = comment_anchor(sr) {
        sr.display_mut().state.set_cursor(Some(anchor));
    }
    if sr.display().cursor().is_none() && matches!(action, ReviewVisual | ReviewOld | ReviewNew) {
        selection::cursor_key(
            sr,
            &KeyEvent {
                key: Key::Down,
                mods: rune::Mods::default(),
            },
            tx,
        );
    }
    if action == ReviewVisual {
        if extending {
            if let Some(c) = sr.display().cursor() {
                let path = sr.display().files()[c.file].path().to_owned();
                sr.pick_file(&path);
            }
        } else if let Some(c) = sr.display().cursor() {
            let path = sr.display().files()[c.file].path().to_owned();
            sr.display_mut()
                .state
                .set_selection(Some(rune_kit::diff::LineRange::line(c.file, c.at)));
            sr.start_range(&path);
        }
        return;
    }
    let key = match action {
        ReviewUp => Key::Up,
        ReviewDown => Key::Down,
        ReviewOld => Key::Left,
        ReviewNew => Key::Right,
        _ => return,
    };
    let shift = extending && matches!(key, Key::Up | Key::Down);
    let ev = KeyEvent {
        key,
        mods: rune::Mods {
            shift,
            ..Default::default()
        },
    };
    if !selection::cursor_key(sr, &ev, tx) {
        return;
    }
    if !shift {
        sr.display_mut().state.set_selection(None);
    }
    if let Some(c) = sr.display().cursor() {
        let path = sr.display().files()[c.file].path();
        if sr.selected_path() == Some(path)
            && (matches!(action, ReviewNew | ReviewOld) || sr.selected_source_hunk().is_none())
            && sr.selected_comment().is_none()
            && !extending
        {
            return;
        }
        let path = path.to_owned();
        if shift {
            sr.start_range(&path);
        } else {
            sr.pick_file(&path);
        }
    }
}

pub(in crate::plugin_host::native) fn edge_hunk(
    sr: &mut SessionReview,
    path: &str,
    forward: bool,
    tx: &mut Tx,
) -> bool {
    let Some(source) = sr.diffs.file_index(path) else {
        return false;
    };
    let hunks = &sr.diffs.files()[source].hunks;
    let mut iter = hunks
        .iter()
        .enumerate()
        .filter(|(_, h)| !h.lines.is_empty());
    let Some((index, _)) = (if forward {
        iter.next()
    } else {
        iter.next_back()
    }) else {
        return false;
    };
    if sr.display().file_index(path).is_none() && sr.display().only().is_some() {
        sr.git.release();
    }
    if !sr.navigate(path, None, tx) {
        return false;
    }
    let Some(file) = sr.display().file_index(path) else {
        return false;
    };
    let Some((_, at)) = sr.projected_hunk(file, source, index) else {
        return false;
    };
    let doc = sr.display_mut();
    doc.state.set_selection(None);
    doc.state.scroll_to_line(file, at, tx);
    doc.state.set_cursor(Some(DiffLine { file, at }));
    sr.pick_hunk(source, index);
    true
}

fn jump(sr: &mut SessionReview, owner: Owner<&str>, action: Bind, tx: &mut Tx) -> bool {
    let forward = matches!(action, ReviewNext | ReviewFirst);
    let edge = matches!(action, ReviewFirst | ReviewLast);
    if !edge && selection::jump(sr, owner, forward, tx) {
        return true;
    }
    // A published comparison can span multiple patch groups. Only its
    // provider knows the next path and how to mount the corresponding group.
    if matches!(owner, Owner::Custom(_)) {
        return false;
    }
    if !edge && sr.display().only().is_none() {
        return true;
    }
    let mut paths: Vec<_> = if sr.display().only().is_none() {
        sr.display()
            .files()
            .iter()
            .map(|f| f.path().to_owned())
            .collect()
    } else {
        opencode_code_view::data::review::sort_review_paths(&sr.listed)
    };
    if !forward {
        paths.reverse();
    }
    let start = if edge {
        0
    } else {
        let Some(at) = paths.iter().position(|p| Some(p.as_str()) == current(sr)) else {
            return true;
        };
        at + 1
    };
    for path in &paths[start..] {
        if edge_hunk(sr, path, forward, tx) {
            break;
        }
    }
    true
}

fn fold(sr: &mut SessionReview, all: bool) {
    let Some(file) = current(sr).and_then(|path| sr.display().file_index(path)) else {
        return;
    };
    let doc = sr.display_mut();
    let collapse = !doc.collapsed(file);
    if all {
        // Rune rebuilds its visible rows per change. Restrict layout to
        // one collapsed header until all files have the new fold state.
        let only = doc.only();
        doc.state.show_only(Some(file));
        doc.state.set_collapsed(file, true);
        for i in 0..doc.files().len() {
            if i == file {
                continue;
            }
            doc.state.set_collapsed(i, collapse);
        }
        doc.state.set_collapsed(file, collapse);
        doc.state.show_only(only);
    } else {
        doc.state.set_collapsed(file, collapse);
    }
}

fn open_path(app: &App, sid: &str, owner: Owner<&str>, sr: &SessionReview) -> Option<String> {
    use crate::plugin_host::services::comments::reviews::local::valid_path;
    use crate::review::{ChangeMode, ReviewHost};
    use opencode_kit::path;

    let file = current(sr)?;
    if sid == "board" || !valid_path(file) {
        return None;
    }
    // The local branch reader runs git diff --relative in the session directory.
    if matches!(owner, Owner::Session(_))
        && (sr.mode == ChangeMode::Turn
            || (sr.mode == ChangeMode::Branch && app.local_branch_review(sid)))
    {
        return Some(file.to_owned());
    }
    let absolute = path::absolute(&app.session_project_root(sid)?, file);
    let relative = path::strip_dir(&absolute, &app.session(sid)?.directory)?;
    valid_path(relative).then(|| relative.to_owned())
}

#[cfg(target_os = "macos")]
fn cursor_line(sr: &SessionReview) -> Option<u32> {
    let doc = sr.display();
    let cursor = if sr.selected_comment().is_some() {
        comment_anchor(sr)?
    } else {
        doc.cursor()?
    };
    if doc.files().get(cursor.file)?.path() != current(sr)? || doc.collapsed(cursor.file) {
        return None;
    }
    let row = doc.row_of_line(cursor.file, cursor.at.side, cursor.at.line)?;
    // Editors show the working file. An unpaired deletion has only its original number.
    Some(doc.row_meta(row)?.new_line.unwrap_or(cursor.at.line))
}

pub(in crate::plugin_host::native) fn route(
    app: &mut App,
    sid: &str,
    owner: Owner<&str>,
    ev: &KeyEvent,
    tx: &mut Tx,
) -> Option<bool> {
    if tx.text_focused() || crate::plugin_host::field_focused(app) || app.find_focused() {
        return None;
    }
    if let Some(key) = tx
        .focused()
        .filter(|k| k.starts_with("rt:") || k.starts_with("ft:") || k.starts_with("rf:"))
    {
        if let Some(path) = key.strip_prefix("rt:")
            && matches!(owner, Owner::Session(_))
            && ReviewCommentContext.matches_tx(ev, tx)
            && super::session_review(app, sid)
                .and_then(|sr| sr.tree.get(path))
                .is_some_and(|node| !node.dir)
        {
            annotation::open_file(app, sid, path.to_owned(), tx);
            return Some(true);
        }
        return None;
    }
    let owned = owner.owned();
    let sr = continuous::review(app, &owned);
    if sr.is_some_and(|s| s.display().find_open() && s.display().find.input.focused) {
        return None;
    }
    #[cfg(target_os = "macos")]
    if SessionOpenIn.matches_tx(ev, tx) && app.active_session_id() == Some(sid) {
        let file = sr.and_then(|sr| Some((open_path(app, sid, owner, sr)?, cursor_line(sr))));
        return Some(crate::open_in::shortcut::open(app, tx, file));
    }
    let Some(action) = bindings()
        .find(|b| b.bind.matches_tx(ev, tx))
        .map(|b| b.bind)
    else {
        // Do not leak disabled or remapped bindings to Rune's fixed defaults.
        if !ev.mods.cmd
            && !ev.mods.alt
            && !ev.mods.ctrl
            && (matches!(ev.key, Key::Up | Key::Down | Key::Left | Key::Right)
                || matches!(&ev.key, Key::Text(s) if matches!(s.as_str(), "j" | "k" | "[" | "]")))
        {
            return Some(false);
        }
        return None;
    };
    if tx.key_repeat()
        && !matches!(
            action,
            ReviewUp
                | ReviewDown
                | ReviewNext
                | ReviewPrevious
                | ReviewNextFile
                | ReviewPrevFile
                | ReviewNextUnread
                | ReviewPrevUnread
        )
    {
        return Some(true);
    }
    match action {
        ReviewFocusPanel | ReviewFocusChat => return Some(false),
        ReviewClear
            if sr.is_none_or(|s| {
                s.display().selection().is_none() && s.selected_path().is_none()
            }) =>
        {
            return Some(false);
        }
        ReviewUp | ReviewDown | ReviewNew | ReviewOld | ReviewClear | ReviewVisual => {
            selection::with_owner(app, &owned, |sr| line_key(sr, action, tx))
        }
        ReviewNext | ReviewPrevious | ReviewFirst | ReviewLast
            if sr.is_some_and(|s| !s.git.filtered()) =>
        {
            let mut handled = false;
            selection::with_owner(app, &owned, |sr| handled = jump(sr, owner, action, tx));
            if !handled {
                send(app, sid, owner, action, None, tx);
            }
            if matches!(owner, Owner::Session(_)) {
                crate::review::request_missing_file_texts(app, sid);
            }
        }
        ReviewFold | ReviewFoldAll => {
            selection::with_owner(app, &owned, |sr| fold(sr, action == ReviewFoldAll))
        }
        ReviewComment | ReviewCommentContext | ReviewAttach => {
            annotate(app, sid, owner, action, tx)
        }
        ReviewOpen => {
            if let Some(path) = sr.and_then(|sr| open_path(app, sid, owner, sr)) {
                if let Some((editor, _)) = crate::open_in::current_non_finder(app) {
                    app.open_in_app(&editor, &path, false);
                } else {
                    app.open_workspace_file(&path, true, None, tx);
                }
            }
        }
        ReviewViewed | ReviewUnviewed => {
            let Some(path) = sr
                .and_then(current)
                .filter(|p| !p.starts_with("./"))
                .map(str::to_owned)
            else {
                return Some(true);
            };
            let mut marked = false;
            selection::with_owner(app, &owned, |sr| {
                if sr.file_viewed(&path) != (action == ReviewViewed) {
                    sr.toggle_viewed(&path);
                }
                marked = sr.file_viewed(&path);
            });
            if marked && action == ReviewViewed {
                send(app, sid, owner, action, None, tx);
            }
        }
        _ => send(app, sid, owner, action, None, tx),
    }
    if matches!(
        action,
        ReviewUp
            | ReviewDown
            | ReviewNew
            | ReviewOld
            | ReviewVisual
            | ReviewNext
            | ReviewPrevious
            | ReviewFirst
            | ReviewLast
            | ReviewNextFile
            | ReviewPrevFile
            | ReviewNextUnread
            | ReviewPrevUnread
            | ReviewFilter
            | ReviewClear
            | ReviewViewed
    ) {
        clear_offer(app, sid, tx);
    }
    tx.instant();
    Some(true)
}

pub(super) fn clear_offer(app: &mut App, sid: &str, tx: &mut Tx) {
    use opencode_feature_annotations::line_comments::selection::{self, State};
    if let State::Shown(offer) | State::Settling { offer, .. } = &app
        .kernel
        .slots
        .untracked(&crate::line_comments::LINE_COMMENTS)
        .selection
        && offer.spot.session == sid
        && offer.spot.surface == crate::line_comments::Surface::Review
    {
        crate::line_comments::split::selection_dispatch(app, selection::Event::Clear, tx);
        tx.clear_text_selection();
    }
}
