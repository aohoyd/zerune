//! Custom diffs follow packages/session-ui/src/v2/components/session-review-file-preview-v2.tsx:
//! annotations belong to the displayed file and side. The plugin owns their actions.
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::App;
use crate::code_view::notes::{Handoff, LineNotes, LineRange};
use crate::line_comments::{card as chrome, external, projection};
use crate::view::UI_SMALL;
use opencode_ui::palette::Pal;
use rune::{El, Tx, col, text};
use rune_kit::diff::Side;
use rune_psychoscript::{Data, NodeArgs, Press};

mod discussion;
mod selection;
use super::super::diff::{companion, gaps::Owner, keyboard, selection as navigation};
use crate::review::SessionReview;
use rune_kit::diff::DiffRowMeta;

pub(in crate::plugin_host::native) fn decorate_selection(
    app: &App, p: &Pal, sr: &SessionReview, meta: DiffRowMeta, mut row: El,
    click: impl Fn(&mut App, &mut Tx, Side) + Clone + 'static,
) -> El {
    // decorate_notes_row wraps annotated lines. Keep the card, editor
    // and the blank space beside them outside the code click target.
    let code = if row.children.first().is_some_and(|c| c.key_ref() == Some("line")) {
        &mut row.children[0]
    } else { &mut row };
    // Bind to the actual split cells. Their width can change with wrapping,
    // a horizontal scroll or a single-column addition/deletion.
    let bind = |cell: &mut El, side| {
        let click = click.clone();
        *cell = std::mem::replace(cell, rune::el())
            .chain_on_background_press(move |app: &mut App, tx: &mut Tx| click(app, tx, side))
            .click_slop(4.);
    };
    if sr.display().mode() == rune_kit::diff::DiffMode::Split {
        code.expand_memo();
        for cell in &mut code.children {
            match cell.key_ref() {
                Some("old") if meta.old_line.is_some() => bind(cell, Side::Old),
                Some("new") if meta.new_line.is_some() => bind(cell, Side::New),
                _ => {}
            }
        }
    } else {
        bind(code, Side::New);
    }
    let selected = selection::Row::resolve(sr, meta);
    let cursor = sr.display().cursor().and_then(|c| {
        let line = match c.at.side { Side::Old => meta.old_line, Side::New => meta.new_line };
        (c.file == meta.file && line == Some(c.at.line)).then_some(c.at.side)
    });
    if selected.is_some() || cursor.is_some() {
        let active = navigation::focused(app);
        selection::gutter(p, meta, selected.as_ref(), cursor, active, code);
        if let Some(selection::Row::Hunk(hunk)) = selected {
            return selection::outline(p, sr, meta, hunk, active, row);
        }
    }
    row
}

impl Origin {
    fn review<'a>(&self, app: &'a App) -> Option<&'a SessionReview> {
        match self {
            Self::Session(sid, _) => super::super::diff::session_review(app, sid),
            Self::Custom(id) => Some(&app.kernel.slots.get(&super::CUSTOM_DIFFS).entries.get(id)?.review),
        }
    }

    fn project(&self, app: &App, annotations: &[Annotation]) {
        let Some(sr) = self.review(app) else { return };
        let Some((id, path)) = sr.selected_comment().zip(sr.selected_path()) else { return };
        let range = annotations.iter().find(|a| a.id == id && a.path == path && !a.legacy)
            .map(|a| (if a.matches(path, Side::Old) { Side::Old } else { Side::New }, a.start_line, a.end_line))
            .or_else(|| {
                let Self::Session(sid, _) = self else { return None };
                let session = app.kernel.slots.get(&crate::line_comments::LINE_COMMENTS)
                    .session(&app.comment_server_for_session(sid), sid)?;
                let range = session.on_file(path).find(|c| c.id == id)?.selection;
                let (start, end) = range.ordered();
                (!range.crosses_sides()).then_some((range.anchor_side(), start, end))
            });
        let doc = sr.display();
        sr.project_comment(range.filter(|&(side, start, end)| {
            start > 0 && start <= end && doc.file_index(path)
                .is_some_and(|file| doc.row_of_line(file, side, end).is_some())
        }));
    }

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
    #[serde(default)]
    mine: bool,
    body: String,
    severity: Option<String>,
    discussion: Option<Box<discussion::Card>>,
    post: Option<Box<chrome::forge::Control>>,
    #[serde(default)]
    legacy: bool,
    #[serde(default)]
    focused: bool,
}

pub(in crate::plugin_host::native) enum Origin {
    Custom(u64),
    Session(String, Rc<crate::line_comments::host::Notes>),
}

struct Notes {
    document: Origin,
    notices: super::request::Notices,
    annotations: Vec<Annotation>,
    controls: HashMap<String, Box<chrome::forge::Control>>,
    interrupt: Option<chrome::forge::Interrupt>,
    focused_draft: Option<String>,
    stamp: u64,
    press: Press,
    hunk_label: Option<String>,
    is_bundled_review: bool,
}

type StampedNotes = (Rc<dyn LineNotes<App>>, u64);

pub(in crate::plugin_host::native) fn from_props(
    app: &App, a: &NodeArgs,
    document: Origin,
) -> Result<Option<StampedNotes>, String> {
    let is_bundled_review = crate::plugin_host::cx::rendering().as_deref() == Some("review") && !a.flag("list");
    let Some(press) = a.press_later("onAnnotation") else {
        if is_bundled_review { document.project(app, &[]); }
        return Ok(None);
    };
    let mut annotations: Vec<Annotation> = a
        .data("annotations")
        .filter(|data| !matches!(data, Data::Map(fields) if fields.is_empty()))
        .map(|v| v.decode())
        .transpose()
        .map_err(|e| format!("ui.diffView annotations: {e}"))?
        .unwrap_or_default();
    let mut hash = DefaultHasher::new();
    annotations.hash(&mut hash);
    if is_bundled_review { document.project(app, &annotations); }
    let mut controls = HashMap::new();
    if is_bundled_review && matches!(document, Origin::Session(..)) {
        annotations.retain_mut(|a| {
            if let Some(post) = a.post.take() {
                controls.insert(a.id.clone(), post);
            }
            !a.legacy
        });
    }
    let interrupt = controls.values().any(|c| c.pending()).then(|| {
        let press = press.clone();
        Rc::new(move |app: &mut App, tx: &mut Tx| {
            press.run(app, tx, vec![("action", Data::String("cancel".into()))]);
        }) as chrome::forge::Interrupt
    });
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
        controls,
        interrupt,
        focused_draft,
        stamp,
        is_bundled_review,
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
    let drafts = host::Notes::new(app.comment_server_for_session(sid), sid, surface);
    Ok(from_props(app, a, Origin::Session(sid.into(), drafts.clone()))?.unwrap_or((drafts, 0)))
}

fn press_range(press: &Press, id: u64, s: &mut App, path: &str, selected: LineRange, tx: &mut Tx) {
    if !s.kernel.slots.untracked(&super::CUSTOM_DIFFS).entries.contains_key(&id) { return; }
    #[cfg(not(target_arch = "wasm32"))]
    if super::super::diff::turns::attach(s, id, path, selected, tx) { return; }
    // The plugin contract takes one side. Keep the starting line for mixed selections.
    let range = if selected.crosses_sides() { LineRange::line(selected.start, selected.side) } else { selected };
    let (start, end) = range.ordered();
    let side = if range.anchor_side() == Side::Old { "old" } else { "new" };
    press.run(s, tx, vec![
        ("path", Data::String(path.into())),
        ("side", Data::String(side.into())),
        ("first", Data::Integer(start.into())),
        ("last", Data::Integer(end.into())),
    ]);
}

impl chrome::forge::Controls for Notes {
    fn control(&self, id: &str) -> Option<&chrome::forge::Control> {
        self.controls.get(id).map(Box::as_ref)
    }

    fn bind(&self, button: El, id: &str, action: &str) -> El {
        let mut args = vec![("value", Data::String(id.into()))];
        if self.is_bundled_review {
            args.push(("action", Data::String(action.into())));
        }
        if action == "confirm" && let Some(ticket) = self.control(id).and_then(|c| c.ticket()) {
            args.push(("ticket", Data::String(ticket.into())));
        }
        self.press.attach(button, args)
    }

    fn interrupt(&self) -> Option<chrome::forge::Interrupt> {
        self.interrupt.clone()
    }
}

impl projection::ReviewControls for Notes {
    fn local_card(&self, app: &App, p: &Pal, path: &str, id: &str, card: El, editable: bool) -> El {
        if !self.is_bundled_review {
            return card;
        }
        let pick = |node| navigation::card(node, self.document.owner(), path, id).click_slop(4.);
        let card = if editable { chrome::bind_header(card, pick) } else { pick(card) };
        if self.selected_comment(app, path) == Some(id) {
            self.highlight(app, p, chrome::you_ink(p), card)
        } else {
            card
        }
    }
}

impl Notes {
    fn highlight(&self, app: &App, p: &Pal, ink: rune::Color, card: El) -> El {
        let card = selection::card(p, navigation::focused(app), ink, card);
        navigation::mark_card(card)
    }

    fn selected_comment<'a>(&'a self, app: &'a App, path: &str) -> Option<&'a str> {
        if !self.is_bundled_review { return self.focused_draft.as_deref(); }
        let sr = self.document.review(app)?;
        sr.selected_comment().filter(|_| sr.selected_path() == Some(path))
    }

    fn draft_rows(&self, app: &App, p: &Pal, path: &str, side: Side, line: u32) -> Vec<El> {
        let Origin::Session(sid, drafts) = &self.document else { return Vec::new() };
        // The Review plugin owns the session diff's action menu, including
        // older drafts that predate verified review locations.
        if self.is_bundled_review && drafts.surface == crate::line_comments::Surface::Review {
            return projection::review_drafts(app, p, drafts, path, side, line, self);
        }
        let mut rows = drafts.annotations(app, p, path, side, line);
        if !rows.is_empty()
            && let Some(id) = self.selected_comment(app, path)
            && let Some(session) = app.kernel.slots.get(&crate::line_comments::LINE_COMMENTS).session(&app.comment_server_for_session(sid), sid)
            && let Some(i) = session.on_file(path)
                .filter(|c| c.selection.anchor_side() == side && c.selection.anchor_line() == line)
                .position(|c| c.id == id)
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
        let base = self.saved_comments_version(app, path);
        if self.is_bundled_review && let Some(sr) = self.document.review(app)
            && sr.selected_path() == Some(path)
        {
            return base ^ sr.target_version().rotate_left(11) ^ (u64::from(navigation::focused(app)) << 63);
        }
        base
    }
    fn saved_comments_version(&self, app: &App, path: &str) -> u64 {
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
    fn has_annotations(&self, app: &App, p: &Pal, path: &str, side: Side, line: u32) -> bool {
        // packages/desktop/crates/opencode-code-view/src/diff/view.rs probes before
        // rendering. Only the end of a range owns a card. Headers also host orphans.
        if line == 0 {
            return !self.file_annotations(app, p, path).is_empty();
        }
        self.annotations.iter().any(|a| a.end_line == line && a.matches(path, side))
            || matches!(&self.document, Origin::Session(_, drafts) if drafts.has_annotations(app, p, path, side, line))
    }

    fn annotations(&self, app: &App, p: &Pal, path: &str, side: Side, line: u32) -> Vec<El> {
        let selected = self.selected_comment(app, path);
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
                    let decorate = |(card, ink)| {
                        if !self.is_bundled_review {
                            return a.mark_focus(card, p);
                        }
                        let card = navigation::card(card, self.document.owner(), path, &a.id).click_slop(4.);
                        if selected == Some(&a.id) {
                            self.highlight(app, p, ink, card)
                        } else {
                            card
                        }
                    };
                    if let Some(card) = &a.discussion {
                        return decorate(card.view(p, a, &self.press, missing));
                    }
                    if let Origin::Session(sid, _) = &self.document
                        && let Some(row) = projection::review_card(
                            app, p, sid, path, &a.id,
                            (!missing && a.start_line > 0).then_some(LineRange {
                                start: a.start_line, end: a.end_line, side: Some(side), end_side: None,
                            }),
                            self,
                        )
                    {
                        return if self.is_bundled_review { row } else { a.mark_focus(row, p) };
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
                    let (card, ink) = chrome::finding_with_ink(p, &a.id, &a.heading, a.severity.as_deref(), context, a.body.clone(), actions);
                    let card = if self.is_bundled_review { card } else {
                        self.press.attach(card, vec![("value", Data::String(a.id.clone()))])
                    };
                    decorate((card, ink))
                }),
        );
        rows
    }
    fn comment_line(&self, s: &mut App, path: &str, side: Option<Side>, line: u32, tx: &mut Tx) {
        let document = match &self.document {
            Origin::Custom(id) => id,
            Origin::Session(sid, _) if self.is_bundled_review => {
                use opencode_feature_annotations::line_comments::selection::edit_review;
                if !edit_review(s, sid, tx) {
                    let at = rune_kit::diff::LineRef::new(side.unwrap_or(Side::New), line);
                    keyboard::offer_comment(s, sid, path, LineRange::line(line, side), at, None, tx);
                    edit_review(s, sid, tx);
                }
                return;
            }
            Origin::Session(_, drafts) => return drafts.comment_line(s, path, side, line, tx),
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
        press_range(&self.press, *document, s, path, selected, tx);
    }
    fn handoff(&self, s: &mut App, path: &str, h: Handoff, tx: &mut Tx) {
        if self.is_bundled_review {
            if let Handoff::Ended(Some(range)) = h {
                navigation::commit_range(s, self.document.owner(), path, range, false);
            } else {
                navigation::choose_side(s, self.document.owner());
            }
        }
        let Origin::Session(sid, drafts) = &self.document else { return };
        if !self.is_bundled_review {
            return drafts.handoff(s, path, h, tx);
        }
        match h {
            Handoff::Ended(Some(r)) => {
                companion::gesture(s, sid, path, r);
                let at = rune_kit::diff::LineRef::new(r.anchor_side(), r.end);
                keyboard::offer_comment(s, sid, path, r, at, None, tx);
            }
            Handoff::Unselected(_) | Handoff::Ended(None) if s.active_session_id() == Some(sid) => {
                companion::clear(s);
            }
            _ => {}
        }
    }
    fn selection_changed(
        &self, s: &mut App, viewer: &str, change: &rune::SelectionChange,
        selected: Option<(&str, LineRange, bool)>, tx: &mut Tx,
    ) {
        let Origin::Session(sid, drafts) = &self.document else {
            return self.text_selection(s, viewer, change.dragging(), selected, tx);
        };
        drafts.selection_changed(s, viewer, change, selected, tx);
        if let (false, Some((path, range, backward))) = (change.dragging(), selected) {
            if self.is_bundled_review {
                navigation::commit_range(s, self.document.owner(), path, range, backward);
            }
            companion::gesture(s, sid, path, range);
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
        if self.is_bundled_review && let (false, Some((path, range, backward))) = (dragging, selected) {
            navigation::commit_range(s, self.document.owner(), path, range, backward);
        }
        if let Origin::Custom(id) = self.document {
            let action = selected.filter(|_| !dragging).map(|(path, range, backward)| {
                let path = path.to_owned();
                let press = self.press.clone();
                let label = opencode_i18n::t!("ui.lineComment.add");
                #[cfg(not(target_arch = "wasm32"))]
                let label = if super::super::diff::turns::pinned(s, id).is_some() {
                    opencode_i18n::t!("rune.review.turn.attach")
                } else { label };
                external::Action {
                    viewer: viewer.to_owned(),
                    backward,
                    label,
                    open: Box::new(move |s, tx| press_range(&press, id, s, &path, range, tx)),
                }
            });
            external::update(s, viewer, action, tx);
        } else if let Origin::Session(_, drafts) = &self.document {
            drafts.text_selection(s, viewer, dragging, selected, tx);
            if let (false, Some((path, r, _)), Origin::Session(sid, _)) =
                (dragging, selected, &self.document)
            {
                companion::gesture(s, sid, path, r);
            }
        }
    }
}

fn missing(doc: &crate::code_view::DiffDocState, path: &str, side: Side, line: u32) -> bool {
    doc.file_index(path).is_none_or(|i| doc.side_line(i, side, line).is_none())
}
