//! `pierre/comment-selection-machine.ts` at a9a35b4b4c. Rune reports a native selection
//! again when the pointer releases. Layout reads track scrolling, resizing and unmounting.

use rune::{Cx, El, Tx, WakeKey, row, text};
use session_view::palette::{Elevate as _, Pal};
use session_view::style::UI_MED;

use super::{LineCommentsHost, Range, Spot, machine};
mod composer;
use composer::Payload;
pub(super) use composer::edit_selected;
pub use composer::{ReviewExcerpt, attach_review_text, edit_review, offer_review};

/// Unique even ASCII `WakeKey` (`b"lnc_sel0"`, LSB `0`) for line-comment selection-settle timers.
const SELECTION_WAKE_KEY: WakeKey = WakeKey::new(0x6c6e_635f_7365_6c30);

pub struct Offer {
    pub viewer: String,
    pub spot: Spot,
    pub range: Range,
    pub backward: bool,
    payload: Payload,
}

#[derive(Default)]
pub enum State<T = Offer> {
    #[default]
    Idle,
    Pressing,
    Settling { due: f64, offer: T },
    Shown(T),
}

impl<T> State<T> {
    pub fn shown(&self) -> Option<&T> {
        match self {
            Self::Shown(offer) => Some(offer),
            _ => None,
        }
    }

    pub fn due(&self, now: f64) -> bool {
        matches!(self, State::Settling { due, .. } if now + 1e-3 >= *due)
    }

    /// Whether Escape should dismiss the selection toolbar (`Settling` or `Shown`).
    pub fn is_active(&self) -> bool {
        matches!(self, State::Settling { .. } | State::Shown(_))
    }
}

pub enum Event<T = Offer> {
    Press,
    Release(T, f64),
    Show(T),
    Tick(f64),
    Clear,
    Add,
}

pub enum Effect<T> {
    None,
    Wait(f64),
    Redraw,
    Open(T),
}

pub fn step<T>(state: &mut State<T>, event: Event<T>) -> Effect<T> {
    match event {
        Event::Show(offer) => *state = State::Shown(offer),
        Event::Press => *state = State::Pressing,
        Event::Clear => *state = State::Idle,
        Event::Release(offer, now) => {
            let due = now + 0.15;
            *state = State::Settling { due, offer };
            return Effect::Wait(due);
        }
        Event::Tick(now) => {
            if !state.due(now) {
                return Effect::None;
            }
            if let State::Settling { offer, .. } = std::mem::take(state) {
                *state = State::Shown(offer);
            }
        }
        Event::Add => {
            if let State::Shown(offer) = std::mem::take(state) {
                return Effect::Open(offer);
            }
        }
    }
    Effect::Redraw
}

pub fn dispatch(host: &mut dyn LineCommentsHost, event: Event, tx: &mut Tx) -> bool {
    // Polls without a deadline leave the tracked store untouched unless a foreign-server offer must clear.
    let event = if let Event::Tick(now) = event {
        match &host.line_comments_untracked().selection {
            State::Settling { offer, .. } | State::Shown(offer)
                if !host.spot_on_active_server(&offer.spot) =>
            {
                Event::Clear
            }
            state if state.due(now) => Event::Tick(now),
            _ => return false,
        }
    } else {
        event
    };
    let was_settling = matches!(host.line_comments_untracked().selection, State::Settling { .. });
    let effect = step(&mut host.line_comments_mut().selection, event);
    match effect {
        Effect::Wait(due) => tx.wake_at_key(SELECTION_WAKE_KEY, due),
        Effect::Open(offer) => {
            if was_settling {
                tx.cancel_wake(SELECTION_WAKE_KEY);
            }
            if host.spot_on_active_server(&offer.spot) {
                tx.clear_text_selection();
                super::line_comment(host, &offer.spot, machine::Event::DraftOpened(offer.range), tx);
            }
        }
        Effect::Redraw => {
            if was_settling {
                tx.cancel_wake(SELECTION_WAKE_KEY);
            }
        }
        Effect::None => return false,
    }
    true
}

fn place_toolbar(
    rects: &[[f32; 4]],
    viewer: [f32; 4],
    zoomed: [f32; 2],
    size: Option<[f32; 2]>,
    backward: bool,
    hover_none: bool,
) -> Option<(f32, f32, bool)> {
    let [left, top, width, height] = viewer;
    let bottom = top + height;
    let first = rects.first()?;
    let last = rects.last()?;
    if last[1] + last[3] <= top || first[1] >= bottom {
        return None;
    }
    let [ox, oy] = zoomed;
    let Some([w, h]) = size else {
        return Some((0.0, 0.0, false));
    };
    let single = (first[1] - last[1]).abs() < 0.5;
    let end = last[0] + last[2];
    let center = if single {
        (first[0] + end) / 2.0
    } else if backward {
        first[0]
    } else {
        end
    };
    let above = first[1] - h - 8.0;
    let below = last[1] + last[3] + 8.0;
    let sides = if single || backward { [above, below] } else { [below, above] };
    let pinned = bottom - h - 8.0;
    let (x, y) = if hover_none {
        (left + (width - w) / 2.0, pinned)
    } else {
        let x = (center - w / 2.0).min(left + width - w - 8.0).max(left + 8.0);
        (x, sides.into_iter().find(|y| *y >= top + 8.0 && *y <= pinned).unwrap_or(pinned))
    };
    Some((x - ox, y - oy, true))
}

fn button_shell(p: &Pal, label: &'static str) -> El {
    row()
        .key("line-comment-add")
        .role("button")
        .label_static(label)
        .px(8.0)
        .h(24.0)
        .center()
        .radius(6.0)
        .hover(p.hover)
        .press(p.pressed)
        .child(text(label).font(UI_MED).color(p.text))
}

fn toolbar_shell(p: &Pal, button: El) -> El {
    row()
        .key("line-comment-toolbar")
        .role("toolbar")
        .label_static(opencode_i18n::t!("ui.lineComment.actions"))
        .keeps_text_selection()
        .padding(2.0)
        .radius(8.0)
        .fill(p.layer1)
        .elevate(p.raised)
        .child(button)
}

pub fn toolbar<H: LineCommentsHost + 'static>(s: &H, p: &Pal, cx: &mut Cx<H>) -> Option<El> {
    let offer = s.line_comments().selection.shown()?;
    if !s.spot_on_active_server(&offer.spot) || s.quote_session() != Some(&offer.spot.session) {
        return None;
    }
    if s.selection_server().is_some() && !matches!(offer.payload, Payload::RangeOnly) {
        return composer::toolbar(s, p, cx, offer);
    }
    toolbar_with(p, cx, &offer.viewer, offer.backward, opencode_i18n::t!("ui.lineComment.add"), |s: &mut H, tx| {
        dispatch(s, Event::Add, tx);
    })
}

/// Plan and plugin reviews own their editor, but share the selection toolbar.
pub fn toolbar_with<H: 'static>(
    p: &Pal, cx: &mut Cx<H>, viewer: &str, backward: bool, label: &'static str,
    on_add: impl Fn(&mut H, &mut Tx) + 'static,
) -> Option<El> {
    let rects = cx.selection_rects();
    let viewer = cx.window_layout(viewer)?;
    let zoomed = cx.layout_with("zoomed", |r| [r[0], r[1]]).unwrap_or_default();
    let size = cx.layout_size("line-comment-toolbar");
    let (x, y, measured) = place_toolbar(&rects, viewer, zoomed, size, backward, cx.hover_none())?;
    let button = button_shell(p, label).on_press(on_add);
    let bar = toolbar_shell(p, button).unmirrored();
    Some(if measured { bar.absolute(x, y).paint_contained_self() } else { bar.absolute(0.0, 0.0).opacity(0.0) })
}
