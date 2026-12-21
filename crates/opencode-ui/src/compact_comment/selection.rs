//! Temporary selection editor. Saved comments in
//! packages/desktop/features/annotations/src/quote/editor.rs already own a draft.
//! Mounting their editable field on reveal would take focus away from the selection.

use std::rc::Rc;

use opencode_i18n::t;
use rune::{
    Chord, ChordKey, ChordMod, El, Mods, Spring, TextEdit, TextStyle, Transition, Tx, TxHandler, col, el, icon, text,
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
    pub alt: bool,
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

fn submit(p: &Pal, cfg: &Row<'_>) -> El {
    let sending = matches!(cfg.phase, Phase::Sending(_));
    let retry = matches!(cfg.phase, Phase::Failed(_));
    let add = match cfg.phase {
        Phase::Offer => true,
        Phase::Editing(edit) | Phase::Failed(edit) => cfg.alt || edit.text.trim().is_empty(),
        Phase::Sending(_) | Phase::TooLong => false,
    };
    let label = if add {
        t!("rune.selection.add")
    } else if retry {
        t!("session.websearch.retry")
    } else {
        match cfg.delivery {
            Delivery::Send => t!("rune.selection.send"),
            Delivery::Queue => t!("ui.promptInput.queue"),
            Delivery::Steer => t!("ui.promptInput.steer"),
        }
    };
    let live = !matches!(cfg.phase, Phase::TooLong);
    let enter = Chord::new(ChordKey::Enter);
    let keys = keymap::caps(if add { enter } else { enter.with(ChordMod::Primary) });
    let glyph = if sending {
        rune_kit::Loader::new().size(16.0).build(&kit(p))
    } else {
        let symbol = if add { &ic::PLUS } else if retry { &ic::REFRESH } else { &ic::ARROW_UP };
        icon(symbol, 16.0).color(submit_ink(p, composer_fill(p), live))
    };
    submit_button(p, live)
        .key("selection-submit")
        .label_static(label)
        .help(label)
        .help_keys(keys)
        .help_above()
        .motion(Spring::NONE)
        .child(glyph)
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

// Rune captures exact chords on pointer-down and discards cancelled presses.
// Every chord containing Alt shows +, so none may fall through to Send.
fn alt_click(mut button: El, add: TxHandler) -> El {
    for extra in [Mods::NONE, Mods::CTRL, Mods::LOGO, Mods::CTRL | Mods::LOGO] {
        button = button
            .on_press_with(Mods::ALT | extra, add.clone())
            .on_press_with(Mods::ALT | Mods::SHIFT | extra, add.clone());
    }
    button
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
    let button = submit(p, &cfg);
    let button = if matches!(cfg.phase, Phase::Sending(_) | Phase::TooLong) {
        button.focusable(false)
    } else {
        let add = Rc::clone(&act);
        let button = alt_click(button, TxHandler::new(move |s: &mut H, tx| add(s, Action::Add, tx)));
        button.on_press(move |s: &mut H, tx: &mut Tx| {
            let action = if tx.press_point().is_none() && tx.mods().alt { Action::Add } else { Action::Send };
            act(s, action, tx);
        })
    };
    body.child(input.child(button)).children(mentions.map(|list| list.max_h(list_height - 8.0)))
}
