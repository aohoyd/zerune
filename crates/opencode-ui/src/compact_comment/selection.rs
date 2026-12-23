//! Temporary selection editor. Saved comments in
//! packages/desktop/features/annotations/src/quote/editor.rs already own a draft.
//! Mounting their editable field on reveal would take focus away from the selection.

use std::rc::Rc;

use opencode_i18n::t;
use rune::{
    Chord, ChordKey, ChordMod, El, Spring, TextEdit, TextStyle, Transition, Tx, col, el, icon, text,
};
use rune_theme_opencode::icons as ic;

use crate::keymap;
use crate::palette::{Elevate as _, Pal, kit};
use crate::style::{UI_SMALL, composer_fill};
use crate::widgets::{submit_button, submit_ink};

pub const KEY: &str = "selection-composer";
pub const FIELD_KEY: &str = "selection-field";

const FIELD: TextStyle = TextStyle::new(13.0, 440.0).lh(20.0).tracking(-0.04);
const WIDTH: f32 = 320.0;
const GAP: f32 = 8.0;
const PAD: f32 = 6.0;
const BUTTON: f32 = 28.0;
pub const OPENING: f32 = BUTTON + PAD * 2.0;
const NOTE: f32 = 20.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Above,
    Below,
    /// Touch layout always stands at the foot of the pane.
    Bottom,
}

pub struct Layout {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub available: f32,
    pub pinned: bool,
}

/// Pane and selected lines are [x, y, width, height] in the overlay's coordinates.
/// Pass the last known edge in `active` for an editor whose anchor may unmount.
/// A live offer (`None`) disappears with the highlight.
pub fn place(
    pane: [f32; 4],
    rects: &[[f32; 4]],
    preferred: Side,
    measured: Option<f32>,
    active: Option<Side>,
) -> Option<Layout> {
    let [x, y, w, h] = pane;
    if w < OPENING || h < OPENING {
        return None;
    }
    let dx = GAP.min((w - OPENING) / 2.0);
    let dy = GAP.min((h - OPENING) / 2.0);
    let width = WIDTH.min(w - dx * 2.0);
    let high = y + dy;
    let low = y + h - dy;
    let mut top = f32::INFINITY;
    let mut bottom = f32::NEG_INFINITY;
    let mut left = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    for &[rx, ry, rw, rh] in rects {
        top = top.min(ry);
        bottom = bottom.max(ry + rh);
        if ry < y + h && ry + rh > y && rx <= x + w && rx + rw >= x {
            left = left.min(rx.max(x));
            right = right.max((rx + rw).min(x + w));
        }
    }
    let pinned = left > right;
    let height = measured.unwrap_or(OPENING).max(OPENING).min(low - high);
    let center = if pinned || preferred == Side::Bottom { x + w * 0.5 } else { (left + right) * 0.5 };
    let left = (center - width * 0.5).clamp(x + dx, (x + w - dx - width).max(x + dx));
    let above = top - GAP - high;
    let below = low - bottom - GAP;
    // Keep the edge facing the highlight fixed as the field wraps. Choose a side
    // using the opening height, then scroll the field when that side fills up.
    let (top, available) = if pinned {
        let fallback = active?;
        let up = if rects.is_empty() { fallback == Side::Above } else { top + bottom < y * 2.0 + h };
        (if up { high } else { low - height }, low - high)
    } else if preferred == Side::Bottom || (above < OPENING && below < OPENING) {
        (low - height, low - high)
    } else if above >= OPENING && (preferred == Side::Above || below < OPENING) {
        (top - GAP - height.min(above), above)
    } else {
        (bottom + GAP, below)
    };
    Some(Layout { left, top, width, available, pinned })
}

#[derive(Clone, Copy)]
pub enum Delivery {
    /// This editor saves feedback for a later decision, with no alternate send.
    Save,
    Send,
    Queue,
    Steer,
}

#[derive(Clone, Copy)]
pub enum Phase<'a> {
    Offer,
    TooLong,
    Editing(&'a TextEdit),
    Sending(&'a TextEdit),
    Failed(&'a TextEdit),
}

pub struct Row<'a> {
    pub phase: Phase<'a>,
    pub delivery: Delivery,
    pub spellcheck: bool,
    /// Original selection, used only while pinned.
    pub source: &'a str,
}

#[derive(Clone, Copy)]
pub enum Action {
    Edit,
    Add,
    Send,
    Discard,
}

pub type Act<H> = Rc<dyn Fn(&mut H, Action, &mut Tx)>;

fn submit(p: &Pal, cfg: &Row<'_>, review: bool) -> (El, Option<Action>) {
    let enter = Chord::new(ChordKey::Enter);
    let add = t!("rune.selection.add");
    let (label, action) = match cfg.phase {
        Phase::Sending(_) | Phase::TooLong => (add, None),
        Phase::Offer if review => (t!("ui.lineComment.add"), Some(Action::Edit)),
        Phase::Editing(edit) | Phase::Failed(edit) if review => {
            if edit.text.trim().is_empty() && matches!(cfg.delivery, Delivery::Save) {
                return (el().key("selection-save-spacer").size(BUTTON, BUTTON), None);
            }
            if edit.text.trim().is_empty() {
                let hint = el().key("selection-enter").size(BUTTON, BUTTON).center()
                    .help(add).help_keys(keymap::caps(enter)).help_above()
                    .child(text("↵").font(FIELD).color(p.muted));
                return (hint, None);
            }
            (t!("rune.selection.save"), Some(Action::Add))
        }
        _ => (add, Some(Action::Add)),
    };
    let live = !matches!(cfg.phase, Phase::TooLong);
    let glyph = if matches!(cfg.phase, Phase::Sending(_)) {
        rune_kit::Loader::new().size(16.0).build(&kit(p))
    } else {
        icon(&ic::PLUS, 16.0).color(submit_ink(p, composer_fill(p), live))
    };
    let button = submit_button(p, live)
        .key("selection-submit")
        .label_static(label)
        .help(label)
        .help_keys(keymap::caps(enter))
        .help_above()
        .motion(Spring::NONE)
        .child(glyph);
    let send = match cfg.phase {
        Phase::Editing(edit) if !edit.text.trim().is_empty() => match cfg.delivery {
            Delivery::Save => return (button, action),
            Delivery::Send => t!("rune.selection.send"),
            Delivery::Queue => t!("ui.promptInput.queue"),
            Delivery::Steer => t!("ui.promptInput.steer"),
        },
        Phase::Failed(edit) if !edit.text.trim().is_empty() => t!("session.websearch.retry"),
        _ => return (button, action),
    };
    (button.help_row(send).help_keys(keymap::caps(enter.with(ChordMod::Primary))), action)
}

fn note(message: &str, p: &Pal) -> El {
    text(message)
        .w_full()
        .font(UI_SMALL)
        .h(NOTE)
        .color(p.muted)
        .truncate()
        .dir(rune::Direction::Auto)
}

/// Only a captured draft receives the host's edit, key and IME callbacks.
pub fn row<H: 'static>(
    p: &Pal,
    layout: Layout,
    cfg: Row<'_>,
    act: Act<H>,
    wire_field: impl FnOnce(El, bool) -> El,
    mentions: Option<El>,
) -> El {
    selection_row(p, layout, cfg, act, wire_field, mentions, false)
}

pub fn selection_row<H: 'static>(
    p: &Pal,
    layout: Layout,
    cfg: Row<'_>,
    act: Act<H>,
    wire_field: impl FnOnce(El, bool) -> El,
    mentions: Option<El>,
    review: bool,
) -> El {
    let mut body = col()
        .key(KEY)
        .role("toolbar")
        .label_static(t!("session.quote.actions"))
        .absolute(layout.left, layout.top)
        .unmirrored()
        .paint_contained_self()
        .w(layout.width)
        .padding(PAD)
        .radius(10.0)
        .fill(composer_fill(p))
        .elevate(p.raised)
        .transition(Transition::none())
        .motion(Spring::NONE)
        .opacity_motion(rune::Anim::INSTANT)
        .preserve_focus_on_press(true)
        .keeps_text_selection()
        .on_press(|_: &mut H| {});
    let mut room = layout.available - OPENING;
    if layout.pinned && room >= NOTE {
        let trimmed = cfg.source.trim_start();
        let bounded = &trimmed[..trimmed.floor_char_boundary(512.min(trimmed.len()))];
        body = body.child(note(bounded.lines().next().unwrap_or_default(), p).key("selection-source"));
        room -= NOTE;
    }
    if matches!(cfg.phase, Phase::Failed(_)) && room >= NOTE {
        body = body.child(note(t!("session.quote.sendFailed"), p).role("alert"));
        room -= NOTE;
    }
    let mentions = mentions.filter(|_| room >= 44.0);
    let list_height = if mentions.is_some() { room.min(188.0) } else { 0.0 };
    let placeholder = t!("rune.selection.placeholder");
    let field = match cfg.phase {
        Phase::Offer => {
            let activate = Rc::clone(&act);
            el().key(FIELD_KEY)
                .role("textbox")
                .label_static(placeholder)
                .w_full()
                .h(BUTTON)
                .center_y()
                .on_press(move |s: &mut H, tx: &mut Tx| activate(s, Action::Edit, tx))
                .child(text(placeholder).font(FIELD).color(p.faint).truncate())
        }
        Phase::TooLong => note(t!("session.quote.tooLong"), p).role("alert"),
        Phase::Editing(edit) | Phase::Failed(edit) | Phase::Sending(edit) => {
            let input = super::compact_input_field(
                edit, FIELD, FIELD_KEY, placeholder, placeholder, 20.0, cfg.spellcheck, p,
            );
            let input = if matches!(cfg.phase, Phase::Sending(_)) { input.inert() } else { wire_field(input, mentions.is_some()) };
            let max_h = (20.0 + room - list_height).clamp(20.0, 160.0);
            let scroll = crate::scroller::scroller("selection-field-scroll").stable_gutter().build::<H>(
                p,
                col().w_full().min_h(20.0).max_h(max_h),
                input,
            );
            col().w_full().py(4.0).child(scroll)
        }
    };
    let mut input = rune::row()
        .key("selection-input")
        .w_full()
        .gap(6.0)
        .items_end()
        .child(col().grow(1.0).shrink().min_w(0.0).child(field));
    if matches!(cfg.phase, Phase::Failed(_)) || matches!(cfg.phase, Phase::Editing(edit) if !edit.text.is_empty()) {
        let discard = Rc::clone(&act);
        let label = t!("rune.selection.discard");
        input = input.child(
            el().key("selection-discard")
                .role("button")
                .label_static(label)
                .help(label)
                .size(20.0, BUTTON)
                .center()
                .radius(4.0)
                .hover(p.hover)
                .press(p.pressed)
                .child(icon(&ic::CLOSE, 16.0).color(p.icon_muted))
                .on_press(move |s: &mut H, tx: &mut Tx| discard(s, Action::Discard, tx)),
        );
    }
    let (button, action) = submit(p, &cfg, review);
    let button = match action {
        Some(action) => button.on_press(move |s: &mut H, tx: &mut Tx| act(s, action, tx)),
        None => button.focusable(false),
    };
    body.child(input.child(button)).children(mentions.map(|list| list.max_h(list_height - 8.0)))
}
