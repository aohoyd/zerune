//! Custom diffs follow packages/session-ui/src/v2/components/session-review-file-preview-v2.tsx:
//! annotations belong to the displayed file and side. The plugin owns their actions.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::App;
use crate::code_view::notes::{Handoff, LineNotes, LineRange};
use crate::line_comments::card as chrome;
use crate::view::UI_SMALL;
use opencode_ui::palette::Pal;
use rune::{El, Tx, col, text};
use rune_kit::diff::Side;
use rune_psychoscript::{Data, NodeArgs, Press};

mod discussion;
use super::super::diff::gaps::Owner;
impl Origin {
    fn owner(&self) -> Owner<&str> {
        match self {
            Self::Session(sid, _) => Owner::Session(sid),
            Self::Custom(id) => Owner::Custom(*id),
        }
    }
}

#[derive(serde::Deserialize, Hash)]
#[serde(rename_all = "camelCase")]
struct Annotation {
    id: String,
    path: String,
    side: crate::line_comments::review::Side,
    start_line: u32,
    end_line: u32,
    heading: String,
    body: String,
    severity: Option<String>,
    discussion: Option<Box<discussion::Card>>,
    #[serde(default)]
    focused: bool,
}

pub(in crate::plugin_host::native) enum Origin {
    Custom(u64),
    Session(String, Rc<dyn LineNotes<App>>),
}

struct Notes {
    document: Origin,
    notices: super::request::Notices,
    annotations: Vec<Annotation>,
    focused_draft: Option<String>,
    stamp: u64,
    press: Press,
    hunk_label: Option<String>,
}

type StampedNotes = (Rc<dyn LineNotes<App>>, u64);

pub(in crate::plugin_host::native) fn from_props(
    a: &NodeArgs,
    document: Origin,
) -> Result<Option<StampedNotes>, String> {
    let Some(press) = a.press_later("onAnnotation") else {
        return Ok(None);
    };
    let annotations: Vec<Annotation> = a
        .data("annotations")
        .filter(|data| !matches!(data, Data::Map(fields) if fields.is_empty()))
        .map(|v| v.decode())
        .transpose()
        .map_err(|e| format!("ui.diffView annotations: {e}"))?
        .unwrap_or_default();
    let mut hash = DefaultHasher::new();
    annotations.hash(&mut hash);
    let notices = match &document {
        #[cfg(not(target_arch = "wasm32"))]
        Origin::Custom(id) => super::super::diff::turns::notices(*id),
        _ => None,
    }.map_or_else(|| super::request::Notices::read(a), Ok)?;
    notices.hash(&mut hash);
    let focused_draft = a.string("focusedDraft").map(str::to_owned);
    focused_draft.hash(&mut hash);
    let stamp = hash.finish();
    Ok(Some((Rc::new(Notes {
        document,
        notices,
        annotations,
        focused_draft,
        stamp,
        hunk_label: a.string("attachHunkLabel").map(str::to_owned),
        press,
    }), stamp)))
}

impl Annotation {
    fn mark_focus(&self, card: El, p: &Pal) -> El {
        if self.focused {
            card.radius(8.0).box_shadow(Pal::ring_out(p.ring))
        } else {
            card
        }
    }

    fn matches(&self, path: &str, side: Side) -> bool {
        self.path == path
            && matches!(
                (self.side, side),
                (crate::line_comments::review::Side::Old, Side::Old)
                    | (crate::line_comments::review::Side::New, Side::New)
            )
    }
}

pub(in crate::plugin_host::native) fn session(app: &App, a: &NodeArgs, sid: &str) -> Result<StampedNotes, String> {
    use crate::line_comments::{Surface, host};
    let surface = if a.flag("list") { Surface::Narrow } else { Surface::Review };
    let drafts = host::Notes::new(app.comment_server_for_session(sid), sid, surface) as Rc<dyn LineNotes<App>>;
    Ok(from_props(a, Origin::Session(sid.into(), drafts.clone()))?.unwrap_or((drafts, 0)))
}

impl Notes {
    // packages/desktop/crates/opencode-code-view/src/diff/view/gesture.rs
    // hands off the completed gutter drag. Preserve both ends even after
    // the viewer has cleared the transient selection.
    fn press_range(&self, s: &mut App, path: &str, selected: LineRange, tx: &mut Tx) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Origin::Custom(id) = self.document
            && super::super::diff::turns::attach(s, id, path, selected, tx)
        {
            return;
        }
        if selected.crosses_sides() {
            return self.plus(s, path, selected.side, selected.start, tx);
        }
        let (start, end) = selected.ordered();
        let side = if selected.anchor_side() == Side::Old { "old" } else { "new" };
        self.press.run(s, tx, vec![
            ("path", Data::String(path.into())),
            ("side", Data::String(side.into())),
            ("first", Data::Integer(start.into())),
            ("last", Data::Integer(end.into())),
        ]);
    }

    fn draft_rows(&self, app: &App, p: &Pal, path: &str, side: Side, line: u32) -> Vec<El> {
        let Origin::Session(sid, drafts) = &self.document else { return Vec::new() };
        let mut rows = drafts.annotations(app, p, path, side, line);
        // The native renderer emits saved drafts in session order before the editor.
        if !rows.is_empty()
            && let Some(id) = &self.focused_draft
            && let Some(session) = app.kernel.slots.get(&crate::line_comments::LINE_COMMENTS).session(&app.comment_server_for_session(sid), sid)
            && let Some(i) = session.on_file(path)
                .filter(|c| c.selection.anchor_side() == side && c.selection.anchor_line() == line)
                .position(|c| c.id == *id)
            && i < rows.len()
        {
            let card = rows.remove(i);
            rows.insert(0, card.radius(8.0).box_shadow(Pal::ring_out(p.ring)));
        }
        rows
    }

    fn hunk_header(&self, path: &str, index: usize) -> Option<El> {
        let Origin::Session(sid, _) = &self.document else {
            return None;
        };
        let (sid, path) = (sid.clone(), path.to_owned());
        let label = self.hunk_label.as_ref()?.clone();
        Some(
            rune::row()
                .key(format!("review-attach-hunk-{index}"))
                .role("button")
                .label(label.clone())
                .focusable(true)
                .child(text(label).font(UI_SMALL))
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    crate::plugin_host::native::diff::companion::attach_hunk(
                        app, &sid, &path, index, tx,
                    )
                }),
        )
    }
}

impl LineNotes<App> for Notes {
    #[cfg(not(target_arch = "wasm32"))]
    fn plus_label(&self, s: &App) -> Option<String> {
        let Origin::Custom(id) = self.document else { return None };
        super::super::diff::turns::pinned(s, id)?;
        Some(opencode_i18n::t!("rune.review.turn.attach").to_owned())
    }

    fn plus_range(&self, s: &mut App, path: &str, range: LineRange, tx: &mut Tx) {
        match &self.document {
            Origin::Session(_, drafts) => drafts.plus_range(s, path, range, tx),
            Origin::Custom(_) => self.press_range(s, path, range, tx),
        }
    }

    fn commented_lines(&self, app: &App, path: &str) -> Vec<(Side,u32)> {
        let mut lines = match &self.document {
            Origin::Session(_, drafts) => drafts.commented_lines(app, path),
            Origin::Custom(_) => Vec::new(),
        };
        for a in self.annotations.iter().filter(|a| a.path == path && a.end_line != 0) {
            lines.push((if a.matches(path, Side::Old) { Side::Old } else { Side::New }, a.end_line));
        }
        lines
    }

    fn file_annotations(&self, app: &App, p: &Pal, path: &str) -> Vec<El> {
        self.annotations(app, p, path, Side::New, 0)
    }

    fn file_header(&self, p: &Pal, path: &str, collapsed: bool) -> Option<El> {
        let title = path.strip_prefix("./")?;
        let count = self.annotations.iter().filter(|a| a.path == path).count();
        Some(discussion::header(p, title, count, collapsed))
    }

    fn file_action(&self, app: &App, pal: &Pal, file: usize) -> Option<El> {
        if let Origin::Custom(id) = self.document && self.notices.incomplete(app, id, file) {
            return None;
        }
        super::super::diff::viewed::action(app, self.document.owner(), *pal, file)
    }

    fn visible_file(&self, app: &mut App, file: usize) {
        if let Origin::Session(sid, _) = &self.document {
            super::super::diff::continuous::visible(app, sid, file);
        } else if let Origin::Custom(id) = self.document
            && let Some(e) = app.kernel.slots.untracked(&super::CUSTOM_DIFFS).entries.get(&id)
            && e.review.git.continuous()
            && let Some(path) = e.review.display().files().get(file).map(|f| f.path())
            && e.review.active_path.as_deref() != Some(path)
        {
            let path = path.to_owned();
            if let Some(e) = app.kernel.slots.get_mut(&super::CUSTOM_DIFFS).entries.get_mut(&id) {
                e.review.active_path = Some(path);
                e.review.stamp += 1;
            }
        }
    }

    fn decorate_diff(&self, app: &App, pal: &Pal, doc: &crate::code_view::DiffDocState, meta: rune_kit::diff::DiffRowMeta, el: El) -> El {
        use rune_kit::diff::DiffRowKind;
        // The general section deliberately has no patch. Rune's empty-file
        // placeholder would say "No changes" immediately below the discussion.
        if meta.kind == DiffRowKind::FileNote {
            let path = doc.files()[meta.file].path();
            if path.starts_with("./") { return rune::el().h(0.); }
            if let Some(note) = self.notices.note(path, pal) { return note; }
        }
        // File-level cards and orphaned line notes are laid out under the header
        // (packages/desktop/crates/opencode-code-view/src/diff/view.rs).
        let annotated = || {
            let path = doc.files()[meta.file].path();
            meta.kind == DiffRowKind::FileHeader
                || meta.old_line.is_some_and(|n| self.commented(app, path, Side::Old, n))
                || meta.new_line.is_some_and(|n| self.commented(app, path, Side::New, n))
        };
        let Origin::Session(sid, _) = &self.document else {
            if let Origin::Custom(id) = self.document
                && let Some(e) = app.kernel.slots.get(&super::CUSTOM_DIFFS).entries.get(&id)
                && e.navigation.borrow().owner().is_some()
            {
                let el = super::super::diff::gaps::decorate(Owner::Custom(id), pal, &e.review, meta, el);
                return e.review.mark_review_row(meta.index, el, annotated);
            }
            return el;
        };
        let Some(sr) = app.kernel.slots.get(&crate::review::REVIEW).sessions.get(sid) else { return el };
        let el = if sr.git.continuous() {
            super::super::diff::gaps::decorate(Owner::Session(sid), pal, sr, meta, el)
        } else { el };
        let el = sr.mark_review_row(meta.index, el, annotated);
        if meta.kind == DiffRowKind::Line && self.hunk_label.is_some() {
            let path = doc.files()[meta.file].path();
            if let Some(i) = sr.diffs.file_index(path) {
                let hunks = &sr.diffs.files()[i].hunks;
                let side = if meta.new_line.is_some() { Side::New } else { Side::Old };
                let Some(line) = meta.new_line.or(meta.old_line) else { return el };
                let index = hunks.partition_point(|h| h.first(side) < line);
                if hunks.get(index).and_then(|h| h.lines.first()).is_some_and(|l| l.number(side) == Some(line))
                    && let Some(button) = self.hunk_header(path, index) {
                    return el.hover_group_focus().child(button.pin(None, Some(2.), Some(12.), None).px(6.).radius(4.).fill(pal.layer1).hover(pal.hover).group_opacity(0.,1.));
                }
            }
        }
        el
    }

    fn version(&self, app: &App, path: &str) -> u64 {
        match &self.document {
            Origin::Custom(_) => self.stamp,
            Origin::Session(_, drafts) => self.stamp ^ drafts.version(app, path).rotate_left(1),
        }
    }
    fn commented(&self, app: &App, path: &str, side: Side, line: u32) -> bool {
        matches!(&self.document, Origin::Session(_, drafts) if drafts.commented(app, path, side, line))
            || self
                .annotations
                .iter()
                .any(|a| a.matches(path, side) && (a.start_line..=a.end_line).contains(&line))
    }
    fn annotations(&self, app: &App, p: &Pal, path: &str, side: Side, line: u32) -> Vec<El> {
        let mut rows = self.draft_rows(app, p, path, side, line);
        let fallback = match &self.document {
            Origin::Custom(id) if line == 0 => app.kernel.slots.get(&super::CUSTOM_DIFFS).entries.get(id)
                .map(|e| e.review.display()),
            Origin::Session(sid, _) if line == 0 => {
                let doc = app
                    .kernel
                    .slots
                    .get(&crate::review::REVIEW)
                    .sessions
                    .get(sid)
                    .map(|sr| sr.display());
                if let Some(doc) = doc
                    && let Some(session) = app
                        .kernel
                        .slots
                        .get(&crate::line_comments::LINE_COMMENTS)
                        .session(&app.comment_server_for_session(sid), sid)
                {
                    // drafts.annotations returns every note on a line, so visit each missing
                    // line once even when several drafts refer to it.
                    let mut seen = std::collections::HashSet::new();
                    for c in session.on_file(path) {
                        let at = (c.selection.anchor_side(), c.selection.anchor_line());
                        if seen.insert(at) && missing(doc, path, at.0, at.1) {
                            rows.push(
                                text(opencode_i18n::t!(
                                    "rune.review.contextFallback",
                                    line = at.1
                                ))
                                .font(UI_SMALL)
                                .color(p.muted),
                            );
                            rows.extend(self.draft_rows(app, p, path, at.0, at.1));
                        }
                    }
                }
                doc
            }
            _ => None,
        };
        rows.extend(
            self.annotations
                .iter()
                .filter_map(|a| {
                    if a.path != path {
                        return None;
                    }
                    if a.matches(path, side) && a.end_line == line {
                        return Some((a, false));
                    }
                    let side = match a.side {
                        crate::line_comments::review::Side::Old => Side::Old,
                        crate::line_comments::review::Side::New => Side::New,
                    };
                    (a.end_line > 0 && missing(fallback?, path, side, a.end_line))
                        .then_some((a, true))
                })
                .map(|(a, missing)| {
                    if let Some(card) = &a.discussion {
                        return a.mark_focus(card.view(p, a, &self.press, missing), p);
                    }
                    if let Origin::Session(sid, _) = &self.document
                        && let Some(row) = crate::line_comments::projection::review_card(
                            app, p, sid, path, &a.id,
                            (!missing && a.start_line > 0).then_some(LineRange {
                                start: a.start_line, end: a.end_line, side: Some(side), end_side: None,
                            }),
                            &|button, action| {
                                let mut args = vec![("value", Data::String(a.id.clone()))];
                                if matches!(action, chrome::Action::Source) {
                                    args.push(("path", Data::String(a.path.clone())));
                                }
                                self.press.attach(button, args)
                            },
                        )
                    {
                        return a.mark_focus(row, p);
                    }
                    let context = missing.then(|| {
                        let saved = match &self.document {
                            Origin::Session(sid, _) if app.active_session_id() == Some(sid) => {
                                crate::plugin_host::services::comments::reviews::local::owner(app, sid)
                                    .and_then(|owner| app.kernel.slots.get(&crate::line_comments::LINE_COMMENTS)
                                        .reviews.local(&owner, Some(&a.id)).into_iter().next())
                            }
                            _ => None,
                        };
                        let mut context = col().w_full().gap(4.0).child(
                            text(opencode_i18n::t!(
                                "rune.review.contextFallback",
                                line = a.end_line
                            ))
                            .font(UI_SMALL)
                            .color(p.muted),
                        );
                        if let Some(crate::line_comments::review::Placement::Line {
                            excerpt, ..
                        }) = saved.map(|c| &c.placement)
                            && !excerpt.is_empty()
                        {
                            context = context.child(
                                text(excerpt.clone())
                                    .font(UI_SMALL)
                                    .color(p.muted)
                                    .wrap_anywhere(),
                            );
                        }
                        context
                    });
                    let action = match &self.document {
                        Origin::Session(sid, _) if app.active_session_id() == Some(sid) && a.id.starts_with("forge:") => {
                            Some(self.press.attach(
                                crate::line_comments::projection::attach_label(p, &a.id),
                                vec![("value", Data::String(a.id.clone())), ("action", Data::String("attach".into()))],
                            ))
                        }
                        Origin::Session(sid, _) if app.active_session_id() == Some(sid) => {
                            Some(crate::line_comments::projection::attach_button(p, &a.id))
                        }
                        _ => None,
                    };
                    let menu = chrome::button(p, format!("review-menu-{}", a.id),
                        opencode_i18n::t!("common.moreOptions"), &rune_theme_opencode::icons::OUTLINE_DOTS);
                    let actions = chrome::tools().children(action).child(self.press.attach(
                        menu, vec![("value", Data::String(a.id.clone()))],
                    ));
                    let card = chrome::finding(p, &a.id, &a.heading, a.severity.as_deref(), context, a.body.clone(), actions);
                    self.press
                        .attach(a.mark_focus(card, p), vec![("value", Data::String(a.id.clone()))])
                }),
        );
        rows
    }
    fn plus(&self, s: &mut App, path: &str, side: Option<Side>, line: u32, tx: &mut Tx) {
        let document = match &self.document {
            Origin::Custom(id) => id,
            Origin::Session(_, drafts) => return drafts.plus(s, path, side, line, tx),
        };
        let side = side.unwrap_or(Side::New);
        let selected = s
            .kernel
            .slots
            .get(&super::CUSTOM_DIFFS)
            .entries
            .get(document)
            .and_then(|e| {
                e.review.display()
                    .selection()
                    .filter(|r| e.review.display().file_index(path) == Some(r.file))
            })
            .filter(|r| r.start.side == side && r.end.side == side)
            .map(crate::code_view::notes::diff_range)
            .filter(|r| r.contains(line, Some(side)))
            .unwrap_or(LineRange::line(line, Some(side)));
        self.press_range(s, path, selected, tx);
    }
    fn handoff(&self, s: &mut App, path: &str, h: Handoff, tx: &mut Tx) {
        #[cfg(not(target_arch = "wasm32"))]
        if let (Origin::Custom(id), Handoff::Ended(Some(range))) = (&self.document, h) {
            super::super::diff::turns::attach(s, *id, path, range, tx);
        }
        if let Origin::Session(_, drafts) = &self.document {
            drafts.handoff(s, path, h, tx);
            if let Origin::Session(sid, _) = &self.document {
                match h {
                    Handoff::Ended(Some(r)) => {
                        crate::plugin_host::native::diff::companion::gesture(s, sid, path, r, tx)
                    }
                    Handoff::Unselected(_) if s.active_session_id() == Some(sid) => {
                        crate::plugin_host::native::diff::companion::clear(s, sid, tx)
                    }
                    _ => {}
                }
            }
        }
    }
    fn text_selection(
        &self,
        s: &mut App,
        viewer: &str,
        dragging: bool,
        selected: Option<(&str, LineRange, bool)>,
        tx: &mut Tx,
    ) {
        if let Origin::Session(_, drafts) = &self.document {
            drafts.text_selection(s, viewer, dragging, selected, tx);
            if let (false, Some((path, r, _)), Origin::Session(sid, _)) =
                (dragging, selected, &self.document)
            {
                crate::plugin_host::native::diff::companion::gesture(s, sid, path, r, tx);
            }
        }
    }
    fn plus_quiet(&self, s: &App) -> bool {
        matches!(&self.document, Origin::Session(_, drafts) if drafts.plus_quiet(s))
    }
    fn pointer_moved(&self, s: &mut App, tx: &mut Tx) {
        match &self.document {
            Origin::Session(_, drafts) => drafts.pointer_moved(s, tx),
            Origin::Custom(_) => tx.live_only(),
        }
    }
}

fn missing(doc: &crate::code_view::DiffDocState, path: &str, side: Side, line: u32) -> bool {
    doc.file_index(path).is_none_or(|i| doc.side_line(i, side, line).is_none())
}
