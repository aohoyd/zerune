use std::rc::Rc;

use crate::line_comments::{
    card::{self, highlight},
    view as comments,
};
use opencode_code_view::notes;
use opencode_i18n::t;
use opencode_ui::palette::Pal;
use opencode_ui::style::{CODE, MD, MD_H};
use opencode_ui::widgets::BODY;
use rune::{El, Span, Tx, col, el, rich, row, text};

use super::markdown::{Kind, Line};
use super::{
    Action, Event, Note, Phase, REVIEWS, Range, Review, Selection, Session, TextSelection,
    dispatch, key,
};
use crate::App;

pub(super) fn viewer(session: &str, proposal: &str) -> String {
    format!("plan-review-lines-{session}-{proposal}")
}

#[derive(Clone)]
pub(super) struct Target {
    pub owner: Rc<Session>,
    pub proposal: Rc<str>,
}

impl Target {
    pub fn new(owner: Session, proposal: &str) -> Self {
        Self {
            owner: Rc::new(owner),
            proposal: Rc::from(proposal),
        }
    }

    pub fn act(&self, app: &mut App, action: Action, tx: &mut Tx) {
        dispatch(app, &self.owner, &self.proposal, Event::Act(action), tx);
    }

    fn anchor(&self, note: Note) -> String {
        format!("plan-comment-menu-{}-{}", self.proposal, note.key())
    }

    pub fn menu(&self, app: &mut App, note: Note, tx: &mut Tx) {
        let target = self.clone();
        opencode_ui::popup::open(
            app,
            comments::comment_menu(),
            self.anchor(note),
            tx,
            move |app: &mut App, picked, tx| match picked {
                Some("edit") => target.act(app, Action::Edit(note), tx),
                Some("delete") => target.act(app, Action::Remove(note), tx),
                _ => {}
            },
        );
    }
}

fn bubble(p: &Pal, target: &Target, note: Note, body: &str, review: &Review, active: bool) -> El {
    let actions = if review.editable() {
        let anchor = target.anchor(note);
        let trigger = comments::overflow_button(p, &anchor)
            .role("button")
            .label_static(t!("common.moreOptions"))
            .hover(p.hover)
            .press(p.pressed);
        let target = target.clone();
        opencode_ui::popup::menu_button(trigger, anchor, move |s: &mut App, tx| {
            target.act(s, Action::Menu(note), tx);
        })
    } else {
        // Keep the header height stable while the editor owns input.
        el().size(20., 20.)
    };
    let mut card = card::local(p, note.key(), actions).child(card::body(p, body.to_owned()));
    if review.editable() {
        let pick = target.clone();
        let edit = target.clone();
        card = card::bind_header(card, |header| {
            header.on_press(move |s: &mut App, tx: &mut Tx| {
                pick.act(s, Action::Select(Selection::Comment(note)), tx);
            })
        })
        .on_press(move |s: &mut App, tx: &mut Tx| edit.act(s, Action::Edit(note), tx));
    }
    if review.selection.selected(note) {
        card = highlight::card(p, active, card::you_ink(p), card);
    }
    card
}

// Typography and outside list markers follow packages/session-ui/src/components/markdown.css.
// Keeping the marker separate also keeps wrapped text aligned under the first word.
fn markdown_line(p: &Pal, line: &Line, source: &str) -> El {
    let literal = |font, color| {
        opencode_ui::style::readable(p, text(source.to_owned()).font(font).color(color).wrap())
    };
    match line.kind {
        Kind::Code => return literal(CODE, p.muted).fill(p.code_bg),
        Kind::HeadingUnderline => return literal(CODE, p.faint),
        Kind::Fence => return literal(CODE, p.faint).fill(p.code_bg),
        Kind::Source => return literal(CODE, p.text),
        _ => {}
    }
    let (font, ink) = match line.kind {
        Kind::Heading(level) => (
            MD_H[level.min(4) - 1],
            if level >= 4 { p.muted } else { p.text },
        ),
        _ => (MD, p.text),
    };
    let mut spans = Vec::with_capacity(line.runs.len());
    for run in &line.runs {
        let mut span = Span::new(run.range.start, run.range.end);
        if run.style.code {
            span = span.mono().weight(530.0).bg(p.inline_code_bg, 4.0);
        }
        if run.style.bold {
            span = span.weight(670.0).color(p.text);
        }
        if run.style.italic {
            span = span.italic();
        }
        spans.push(span);
    }
    if line.text.is_empty() && line.marker.is_none() {
        return literal(font, ink);
    }
    let content = opencode_ui::style::readable(p, rich(line.text.clone(), spans))
        .font(font)
        .color(ink)
        .wrap()
        .min_w(0.0)
        .grow(1.0);
    if line.list_depth == 0 {
        return content;
    }
    row()
        .items_start()
        .pl(16.0 * line.list_depth.saturating_sub(1) as f32)
        .child(
            text(line.marker.clone().unwrap_or_default())
                .font(MD)
                .color(p.text)
                .min_w(24.0),
        )
        .gap(8.0)
        .child(content)
}

pub(super) const NUMBER_WIDTH: f32 = 40.;
pub(super) const SELECTION_GUTTER: &str = "plan-selection-gutter";
const GUTTER: f32 = NUMBER_WIDTH + 12.;

fn line_row(p: &Pal, target: &Target, review: &Review, line: usize, active: bool) -> El {
    let Some(source) = review.lines.line(line as u32 + 1) else {
        return el();
    };
    let marked = review
        .reference()
        .is_some_and(|r| (r.first..=r.last).contains(&line));
    let ink = if marked && (active || p.forced) {
        highlight::blue(p)
    } else {
        p.faint
    };
    let mut number = col()
        .w(NUMBER_WIDTH)
        .pl(10.)
        .pt(3.)
        .child(text((line + 1).to_string()).font(BODY.mono()).color(ink));
    if marked {
        number = number.child(highlight::Mark::Strong(highlight::blue(p)).stripe(
            p,
            active,
            (0., 0.),
            true,
        ));
    }
    if review.cursor() == Some(line) {
        number = number.child(highlight::cursor_stripe(p, active, 0., 0.));
    }
    if review.editable() {
        let add = target.clone();
        let range = review.comment_range(line);
        if review.text.range() == Some(range) {
            // Like the toolbar in packages/desktop/features/annotations/src/line_comments/selection.rs,
            // keep the excerpt through any redraw between pointer down and activation.
            number = number.key(SELECTION_GUTTER).keeps_text_selection();
        }
        number = number
            .role("button")
            .label(format!("{} · {}", t!("ui.lineComment.add"), line + 1))
            .on_press(move |app: &mut App, tx: &mut Tx| add.act(app, Action::Add(range, line), tx));
    }
    let mut code = row()
        .key(format!("plan-source-{line}"))
        .w_full()
        .min_h(24.)
        .gap(12.)
        .child(number)
        .child(col().py(3.).min_w(0.).grow(1.).child(markdown_line(
            p,
            &review.formatted[line],
            source,
        )));
    if review.editable() {
        let pick = target.clone();
        code = code
            .chain_on_background_press(move |app: &mut App, tx: &mut Tx| {
                pick.act(app, Action::Select(Selection::Cursor(line)), tx);
            })
            .click_slop(4.);
    }
    let mut item = col().w_full().child(code);
    let annotations: Vec<_> = review
        .notes
        .range(Note::on(line))
        .map(|(&id, body)| bubble(p, target, id, body, review, active))
        .collect();
    if !annotations.is_empty() {
        item = item.child(notes::annotation_row(p, GUTTER, annotations));
    }
    item
}

pub(crate) fn render(app: &App, p: &Pal, ctx: &crate::panels::PanelViewCtx<'_>) -> El {
    // Narrow windows keep the desktop pane mounted offscreen. Only the
    // displayed viewer can own the editor's layout and reveal keys.
    if ctx.mobile != app.narrow() {
        return el();
    }
    let session = ctx.session_id;
    let owner = key(app, session);
    let Some(review) = app.kernel.slots.get(&REVIEWS).sessions.get(&owner) else {
        return el();
    };
    let target = Target::new(owner, &review.id);
    let rows = target.clone();
    let pal = *p;
    let viewer = viewer(session, &review.id);
    let active = super::keys_active(app);
    let content = col()
        .key("source-bands")
        .selection_group(true)
        .on_selection_change(move |app: &mut App, change, tx| {
            let at = change
                .selection()
                .filter(|_| !change.dragging())
                .and_then(|sel| {
                    // Ignore card and menu text, even when it shares a virtual row.
                    let mut lines =
                        sel.texts()
                            .iter()
                            .filter(|t| t.is_selected())
                            .filter_map(|t| {
                                t.path().rsplit('/').find_map(|k| {
                                    k.strip_prefix("plan-source-")?.parse::<usize>().ok()
                                })
                            });
                    let first = lines.next()?;
                    let range = Range::new(first, lines.next_back().unwrap_or(first));
                    Some(TextSelection::Selected {
                        range,
                        backward: sel.backward(),
                    })
                });
            if at.is_some()
                || app
                    .kernel
                    .slots
                    .untracked(&REVIEWS)
                    .sessions
                    .get(&*target.owner)
                    .is_some_and(|r| r.text.range().is_some() && r.editable())
            {
                target.act(app, Action::Text(at.unwrap_or(TextSelection::None)), tx);
            }
        })
        .w_full()
        .padding(8.)
        .growth(rune::GrowthSpec::default())
        // A physical line is a reveal target, even before Rune measures its wrapped height.
        .virtual_rows(
            review.lines.len() as usize,
            26.,
            |_: &App, line| format!("line-{line}").into(),
            move |app: &App, line| {
                let Some(review) = app
                    .kernel
                    .slots
                    .get(&REVIEWS)
                    .sessions
                    .get(&*rows.owner)
                    .filter(|r| r.id == rows.proposal.as_ref())
                else {
                    return el();
                };
                line_row(&pal, &rows, review, line, active)
            },
        )
        .virtual_rows_version(&review.id);
    let scroll = opencode_ui::scroller::scroller(viewer)
        .stable_gutter()
        .build::<App>(p, col().w_full().min_h(0.0).grow(1.0), content);
    let mut panel = col().w_full().h_full().min_h(0.0).child(scroll);
    if let Phase::Failed(message) = &review.phase {
        panel = panel.child(
            text(message.clone())
                .font(BODY)
                .color(p.text)
                .wrap()
                .px(12.0),
        );
    }
    panel
}
