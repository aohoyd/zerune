//! Reuse Review's compact selection row. A plan accepts a single text decision,
//! so Enter saves feedback and there is no alternate chat send.
use super::{
    Action, Note, Phase, REVIEWS, TextSelection, key,
    view::{NUMBER_WIDTH, SELECTION_GUTTER, Target, viewer},
};
use crate::App;
use opencode_feature_annotations::selection_composer as composer;
use opencode_kernel::{KernelBuilder, OverlayRegistration};
use opencode_ui::compact_comment::selection as ui;
use rune::{Cx, El, Key, TextEdit, Tx};
use std::rc::Rc;

pub(super) const FIELD: &str = "plan-review-comment-input";
const OVERLAY: &str = "plan-review-editor";

pub(super) enum Anchor {
    Source(usize),
    Card(Note),
}

pub(super) struct Draft {
    pub note: Note,
    anchor: Anchor,
    pub field: TextEdit,
}

impl Draft {
    pub fn line(&self) -> usize {
        match self.anchor {
            Anchor::Source(line) => line,
            Anchor::Card(note) => note.range.last,
        }
    }

    pub fn new(note: Note, anchor: Anchor, body: &str) -> Self {
        let mut field = TextEdit::new(body);
        field.focused = true;
        Self {
            note,
            anchor,
            field,
        }
    }
}

impl Target {
    fn field<'a>(&self, app: &'a mut App, note: Note) -> &'a mut TextEdit {
        let reviews = app.kernel.slots.get_mut(&REVIEWS);
        if let Some(review) = reviews.sessions.get_mut(&*self.owner)
            && review.id == self.proposal.as_ref()
            && let Phase::Editing(draft) = &mut review.phase
            && draft.note == note
        {
            return &mut draft.field;
        }
        &mut reviews.spare
    }

    fn wire(&self, input: El, note: Note) -> El {
        let edit = self.clone();
        let keys = self.clone();
        input
            .key(FIELD)
            .on_edit(move |app: &mut App| edit.field(app, note))
            .on_input_key(move |app: &mut App, ev: &rune::KeyEvent, tx: &mut Tx| {
                // packages/ui/src/data-display/line-comment/machine.ts
                if keys.field(app, note).is_composing() {
                    return false;
                }
                let action = match ev.key {
                    Key::Escape => Action::Cancel,
                    Key::Enter if !ev.mods.shift && !ev.mods.alt => Action::Save,
                    _ => return false,
                };
                if !tx.key_repeat() {
                    keys.act(app, action, tx);
                }
                true
            })
    }
}

fn overlay(app: &App, cx: &mut Cx<App>) -> Option<El> {
    if app.kernel.slots.get(&REVIEWS).sessions.is_empty() {
        return None;
    }
    let owner = key(app, app.active_session_id()?);
    let review = app.kernel.slots.get(&REVIEWS).sessions.get(&owner)?;
    let (phase, line, range) = match &review.phase {
        Phase::Editing(d) => (ui::Phase::Editing(&d.field), d.line(), d.note.range),
        Phase::Reading | Phase::Failed(_) => (
            ui::Phase::Offer,
            review.text.endpoint()?,
            review.text.range()?,
        ),
        Phase::Sending => return None,
    };
    // A hidden pane can retain layout. Follow panel visibility as in
    // packages/desktop/features/panels/src/state/mod.rs.
    let visible = if app.narrow() {
        app.narrow_view() == super::TAB
    } else {
        app.side_tab_visible(super::TAB)
    };
    if !visible {
        return None;
    }
    let viewer = viewer(&owner.1, &review.id);
    let pane = cx.window_layout(&viewer)?;
    let target = Target::new(owner, &review.id);
    let mut preferred = ui::Side::Below;
    let rect = if let Phase::Editing(d) = &review.phase
        && let Anchor::Card(note) = d.anchor
    {
        cx.window_layout_in(&viewer, &note.key())
    } else if let TextSelection::Selected {
        backward,
        range: selected,
    } = review.text
        && selected == range
    {
        let boxes = cx.selection_rects();
        if backward
            || boxes
                .first()
                .zip(boxes.last())
                .is_some_and(|(a, b)| (a[1] - b[1]).abs() < 0.5)
        {
            preferred = ui::Side::Above;
        }
        (if backward {
            boxes.first()
        } else {
            boxes.last()
        })
        .map(|&[x, y, w, h]| [if backward { x } else { x + w }, y, 0., h])
    } else {
        None
    };
    let rect = rect.or_else(|| {
        cx.window_layout_in(&viewer, &format!("plan-source-{line}"))
            .map(|[x, y, _, h]| [x + NUMBER_WIDTH, y, 0., h])
    });
    let draft = match &review.phase {
        Phase::Editing(d) => Some(d.note),
        _ => None,
    };
    let size = cx.layout_size(OVERLAY);
    let mut layout = ui::place(
        pane,
        rect.as_slice(),
        if cx.hover_none() {
            ui::Side::Bottom
        } else {
            preferred
        },
        size.map(|[_, h]| h),
        draft.map(|_| preferred),
    )?;
    if let Some([x, y]) = cx.layout_with("zoomed", |r| [r[0], r[1]]) {
        layout.left -= x;
        layout.top -= y;
    }
    let cfg = ui::Row {
        phase,
        delivery: ui::Delivery::Save,
        spellcheck: app.settings.spellcheck,
        source: review.lines.line(line as u32 + 1).unwrap_or_default(),
    };
    let submit = target.clone();
    let act = Rc::new(move |app: &mut App, action, tx: &mut Tx| {
        let action = match action {
            ui::Action::Edit => Action::Add(range, line),
            ui::Action::Add => Action::Save,
            ui::Action::Discard => Action::Cancel,
            ui::Action::Send => return,
        };
        submit.act(app, action, tx);
    });
    let wire = |el, _| match draft {
        Some(note) => target.wire(el, note),
        None => el,
    };
    let p = crate::palette::pal(app.dark(cx));
    Some(
        ui::selection_row(&p, layout, cfg, act, wire, None, true)
            .key(OVERLAY)
            .label_static(opencode_i18n::t!("ui.lineComment.add"))
            .on_any_press(move |app: &mut App, button, at, tx| {
                if draft.is_none()
                    && button == rune::PointerButton::Primary
                    && tx.is_hovered(SELECTION_GUTTER)
                {
                    return;
                }
                if composer::outside(size, at) {
                    target.act(
                        app,
                        if draft.is_some() {
                            Action::Outside
                        } else {
                            Action::Text(TextSelection::None)
                        },
                        tx,
                    );
                }
            }),
    )
}

pub(super) fn register(builder: &mut KernelBuilder<App>) {
    builder.register_overlay(
        OverlayRegistration::<App>::new("overlay.plan_review")
            .with_render(crate::overlays::layer::FLOATING_CHROME, |app, cx| {
                overlay(app, cx).into_iter().collect()
            })
            .above("overlay.selection_composer"),
    );
}
