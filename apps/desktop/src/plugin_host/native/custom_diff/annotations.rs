//! Custom diffs follow packages/session-ui/src/v2/components/session-review-file-preview-v2.tsx:
//! annotations belong to the displayed file and side. The plugin owns their actions.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::App;
use crate::code_view::notes::{Handoff, LineNotes, LineRange};
use crate::view::UI_SMALL;
use opencode_ui::palette::{Pal, over};
use rune::{El, Tx, col, text};
use rune_kit::diff::Side;
use rune_psychoscript::{Data, NodeArgs, Press};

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
}

pub(in crate::plugin_host::native) enum Origin {
    Custom(u64),
    Session(String, Rc<dyn LineNotes<App>>),
}

struct Notes {
    document: Origin,
    annotations: Vec<Annotation>,
    stamp: u64,
    press: Press,
    hunk_label: Option<String>,
}

pub(in crate::plugin_host::native) fn from_props(
    a: &NodeArgs,
    document: Origin,
) -> Result<Option<Rc<dyn LineNotes<App>>>, String> {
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
    Ok(Some(Rc::new(Notes {
        document,
        annotations,
        stamp: hash.finish(),
        hunk_label: a.string("attachHunkLabel").map(str::to_owned),
        press,
    })))
}

impl Annotation {
    fn matches(&self, path: &str, side: Side) -> bool {
        self.path == path
            && matches!(
                (self.side, side),
                (crate::line_comments::review::Side::Old, Side::Old)
                    | (crate::line_comments::review::Side::New, Side::New)
            )
    }
}

pub(in crate::plugin_host::native) fn session(a: &NodeArgs, sid: &str) -> Result<Rc<dyn LineNotes<App>>, String> {
    use crate::line_comments::{Surface, host};
    let surface = if a.flag("list") { Surface::Narrow } else { Surface::Review };
    let drafts = host::Notes::new(sid, surface) as Rc<dyn LineNotes<App>>;
    Ok(from_props(a, Origin::Session(sid.into(), drafts.clone()))?.unwrap_or(drafts))
}

impl Notes {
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
    fn plus_range(&self, s: &mut App, path: &str, range: LineRange, tx: &mut Tx) {
        match &self.document {
            Origin::Session(_, drafts) => drafts.plus_range(s, path, range, tx),
            Origin::Custom(_) => self.plus(s, path, range.side, range.start, tx),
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

    fn file_action(&self, app: &App, pal: &Pal, file: usize) -> Option<El> {
        let Origin::Session(sid, _) = &self.document else { return None };
        super::super::diff::viewed::action(app, sid, *pal, file)
    }

    fn visible_file(&self, app: &mut App, file: usize) {
        if let Origin::Session(sid, _) = &self.document {
            super::super::diff::continuous::visible(app, sid, file);
        }
    }

    fn decorate_diff(&self, app: &App, pal: &Pal, doc: &crate::code_view::DiffDocState, meta: rune_kit::diff::DiffRowMeta, el: El) -> El {
        use rune_kit::diff::DiffRowKind;
        let Origin::Session(sid, _) = &self.document else { return el };
        if meta.kind == DiffRowKind::FileHeader && !doc.collapsed(meta.file) {
            let path = doc.files()[meta.file].path();
            let rows = self.annotations(app, pal, path, Side::New, 0);
            if !rows.is_empty() { return col().w_full().child(el).children(rows); }
        }
        let Some(sr) = app.kernel.slots.get(&crate::review::REVIEW).sessions.get(sid) else { return el };
        let el = if sr.git.continuous() {
            super::super::diff::gaps::decorate(sid, pal, doc, meta, el)
        } else { el };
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
        let mut rows = match &self.document {
            Origin::Session(_, drafts) => drafts.annotations(app, p, path, side, line),
            Origin::Custom(_) => Vec::new(),
        };
        let fallback = match &self.document {
            Origin::Session(sid, drafts) if line == 0 => {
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
                        .session(sid)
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
                            rows.extend(drafts.annotations(app, p, path, at.0, at.1));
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
                    let ink = match a.severity.as_deref() {
                        Some("critical") => p.danger,
                        Some("warning") => p.warning,
                        Some("info") => p.info,
                        _ => p.muted,
                    };
                    let card = col()
                        .key(format!("review-note-{}", a.id))
                        .w_full()
                        .gap(4.0)
                        .px(8.0)
                        .py(8.0)
                        .radius(6.0)
                        .fill(over(p.layer1, ink, 0.08))
                        .hover(p.hover)
                        .child(
                            text(a.heading.clone())
                                .font(UI_SMALL)
                                .color(ink)
                                .wrap_anywhere(),
                        );
                    let card = if missing {
                        let saved = match &self.document {
                            Origin::Session(sid, _) if app.active_session_id() == Some(sid) => {
                                crate::plugin_host::services::comments::reviews::local::owner(app, sid)
                                    .and_then(|owner| app.kernel.slots.get(&crate::line_comments::LINE_COMMENTS)
                                        .reviews.local(&owner, Some(&a.id)).into_iter().next())
                            }
                            _ => None,
                        };
                        let mut card = card.child(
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
                            card = card.child(
                                text(excerpt.clone())
                                    .font(UI_SMALL)
                                    .color(p.muted)
                                    .wrap_anywhere(),
                            );
                        }
                        card
                    } else {
                        card
                    };
                    let card = card.child(
                        text(a.body.clone())
                            .font(UI_SMALL)
                            .color(p.text)
                            .wrap_anywhere(),
                    );
                    self.press
                        .attach(card, vec![("value", Data::String(a.id.clone()))])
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
                e.diffs
                    .selection()
                    .filter(|r| e.diffs.file_index(path) == Some(r.file))
            })
            .filter(|r| r.start.side == side && r.end.side == side)
            .map(crate::code_view::notes::diff_range)
            .filter(|r| r.contains(line, Some(side)))
            .unwrap_or(LineRange::line(line, Some(side)));
        let (start, end) = selected.ordered();
        self.press.run(
            s,
            tx,
            vec![
                ("path", Data::String(path.into())),
                (
                    "side",
                    Data::String(if side == Side::Old { "old" } else { "new" }.into()),
                ),
                ("first", Data::Integer(start.into())),
                ("last", Data::Integer(end.into())),
            ],
        );
    }
    fn handoff(&self, s: &mut App, path: &str, h: Handoff, tx: &mut Tx) {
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
