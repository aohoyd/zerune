use std::rc::Rc;

use crate::line_comments::{external, view as comments};
use opencode_code_view::notes;
use opencode_i18n::t;
use opencode_ui::palette::{Pal, kit};
use opencode_ui::style::{CODE, MD, MD_H};
use opencode_ui::widgets::{BODY, button};
use rune::{El, Key, Span, TextEdit, Tx, col, el, rich, row, text};
use rune_kit::{ButtonVariant, ControlSize};

use super::markdown::{Kind, Line};
use super::{Action, Event, Phase, REVIEWS, Review, Session, dispatch, key};
use crate::App;

pub(super) const FIELD: &str = "plan-review-comment-input";

#[derive(Clone)]
struct Target {
    owner: Rc<Session>,
    proposal: Rc<str>,
}

impl Target {
    fn act(&self, app: &mut App, action: Action, tx: &mut Tx) {
        dispatch(app, &self.owner, &self.proposal, Event::Act(action), tx);
    }

    fn button(
        &self,
        p: &Pal,
        label: &str,
        action: Action,
        variant: ButtonVariant,
        disabled: bool,
    ) -> El {
        let target = self.clone();
        button(label, variant)
            .control_size(ControlSize::Small)
            .disabled(disabled)
            .on_press(move |app: &mut App, tx: &mut Tx| target.act(app, action, tx))
            .build(&kit(p))
    }

    fn field<'a>(&self, app: &'a mut App, line: usize) -> &'a mut TextEdit {
        let reviews = app.kernel.slots.get_mut(&REVIEWS);
        if let Some(review) = reviews.sessions.get_mut(&*self.owner)
            && review.id == self.proposal.as_ref()
            && let Phase::Editing {
                line: editing,
                field,
            } = &mut review.phase
            && *editing == line
        {
            return field;
        }
        &mut reviews.spare
    }
}

fn editor(app: &App, p: &Pal, target: &Target, field: &TextEdit, line: usize, editing: bool) -> El {
    let edit_target = target.clone();
    let key_target = target.clone();
    let input = opencode_ui::style::field(field, comments::V2_TEXT)
        .key(FIELD)
        .label_static(t!("ui.lineComment.add"))
        .w_full()
        .h(64.0)
        .color(p.text)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .placeholder(t!("ui.lineComment.contextPlaceholder"), p.faint)
        .spellcheck(app.settings.spellcheck)
        .on_edit(move |app: &mut App| edit_target.field(app, line))
        .on_input_key(move |app: &mut App, ev: &rune::KeyEvent, tx: &mut Tx| {
            if key_target.field(app, line).is_composing() {
                return false;
            }
            let action = match ev.key {
                Key::Escape => Action::Cancel,
                Key::Enter if !ev.mods.shift && !ev.mods.alt => Action::Save,
                _ => return false,
            };
            key_target.act(app, action, tx);
            true
        });
    let label = if editing {
        t!("common.save")
    } else {
        t!("ui.lineComment.submit")
    };
    let actions = row()
        .gap(8.0)
        .center_y()
        .child(target.button(
            p,
            t!("ui.lineComment.cancel"),
            Action::Cancel,
            ButtonVariant::Ghost,
            false,
        ))
        .child(target.button(
            p,
            label,
            Action::Save,
            ButtonVariant::Contrast,
            field.text.trim().is_empty(),
        ));
    comments::editor_frame::<App>(p, "plan-comment-editor".into(), input, actions)
}

fn bubble(p: &Pal, target: &Target, line: usize, body: &str, editable: bool) -> El {
    let anchor = format!("plan-comment-menu-{}-{line}", target.proposal);
    let mut trigger = comments::overflow_button(p, &anchor)
        .role("button")
        .label_static(t!("common.moreOptions"))
        .hover(p.hover)
        .press(p.pressed);
    if editable {
        let target = target.clone();
        trigger =
            opencode_ui::popup::menu_button(trigger, anchor.clone(), move |s: &mut App, tx| {
                let target = target.clone();
                opencode_ui::popup::open(
                    s,
                    comments::comment_menu(),
                    anchor.clone(),
                    tx,
                    move |s: &mut App, picked, tx| match picked {
                        Some("edit") => target.act(s, Action::Edit(line), tx),
                        Some("delete") => target.act(s, Action::Remove(line), tx),
                        _ => {}
                    },
                );
            });
    }
    let card = comments::comment_bubble(p, format!("plan-comment-{line}"), body, trigger);
    if !editable {
        return card;
    }
    let target = target.clone();
    card.on_press(move |s: &mut App, tx: &mut rune::Tx| target.act(s, Action::Edit(line), tx))
}

// Typography and outside list markers follow packages/session-ui/src/components/markdown.css.
// Keeping the marker separate also keeps wrapped text aligned under the first word.
fn markdown_line(p: &Pal, line: &Line, source: &str) -> El {
    let literal = |font, color| opencode_ui::style::readable(p, text(source.to_owned()).font(font).color(color).wrap());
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

fn line_row(app: &App, p: &Pal, target: &Target, review: &Review, line: usize, source: &str) -> El {
    const GUTTER: f32 = 40.0;
    let editable = matches!(review.phase, Phase::Reading | Phase::Failed(_));
    let label = t!("ui.lineComment.add");
    let mut number = text((line + 1).to_string())
        .font(BODY.mono())
        .color(p.faint)
        .w(GUTTER);
    if editable {
        let target = target.clone();
        number = number
            .role("button")
            .label(format!("{label} · {}", line + 1))
            .on_press(move |app: &mut App, tx: &mut rune::Tx| target.act(app, Action::Edit(line), tx));
    }
    let row = row()
        .w_full()
        .min_h(24.0)
        .py(3.0)
        .items_start()
        .child(number)
        .child(col().min_w(0.0).grow(1.0).child(markdown_line(
            p,
            &review.formatted[line],
            source,
        )));
    let mut item = col().key(format!("line-{line}")).w_full().child(row);
    let note = review.notes.get(&line);
    let annotation = match &review.phase {
        Phase::Editing {
            line: editing,
            field,
        } if *editing == line => Some(editor(app, p, target, field, line, note.is_some())),
        _ => note.map(|body| bubble(p, target, line, body, editable)),
    };
    if let Some(annotation) = annotation {
        item = item.child(notes::annotation_row(p, GUTTER, vec![annotation]));
    }
    item
}

pub(crate) fn render(app: &App, p: &Pal, session: &str) -> El {
    let owner = key(app, session);
    let Some(review) = app.kernel.slots.get(&REVIEWS).sessions.get(&owner) else {
        return el();
    };
    let target = Target {
        owner: Rc::new(owner),
        proposal: Rc::from(review.id.as_str()),
    };
    // FileViewer mounts measured bands of source lines. An editor or wrapped
    // comment changes its band's measured height without shifting line anchors.
    let rows = target.clone();
    let pal = *p;
    let band_lines = opencode_code_view::BAND_LINES as usize;
    let count = review.lines.len() as usize;
    let viewer = format!("plan-review-lines-{session}-{}", review.id);
    let watch = viewer.clone();
    let editable = matches!(review.phase, Phase::Reading | Phase::Failed(_));
    let content = col()
        .key("source-bands")
        .selection_group(true)
        .on_selection_change(move |app: &mut App, change, tx| {
            let action = change.selection().filter(|_| editable && !change.dragging()).and_then(|sel| {
                // Plan comments are anchored to one line, where the selection ends.
                let mut texts = sel.texts().iter().filter(|t| t.is_selected());
                let end = if sel.backward() { texts.next()? } else { texts.next_back()? };
                let line = end.path().rsplit('/').find_map(|k| k.strip_prefix("line-")?.parse().ok())?;
                let target = target.clone();
                Some(external::Action {
                    viewer: watch.clone(),
                    backward: sel.backward(),
                    label: t!("ui.lineComment.add"),
                    open: Box::new(move |app, tx| target.act(app, Action::Edit(line), tx)),
                })
            });
            external::update(app, &watch, action, tx);
        })
        .w_full()
        .padding(8.0)
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            count.div_ceil(band_lines),
            26.0 * band_lines as f32,
            |_: &App, band| format!("band-{band}").into(),
            move |app: &App, band| {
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
                let first = band * band_lines;
                col()
                    .w_full()
                    .children((first..(first + band_lines).min(count)).filter_map(|line| {
                        let source = review.lines.line(line as u32 + 1)?;
                        Some(line_row(app, &pal, &rows, review, line, source))
                    }))
            },
        )
        .virtual_rows_version(&review.id);
    let scroll =
        opencode_ui::scroller::scroller(viewer)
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
