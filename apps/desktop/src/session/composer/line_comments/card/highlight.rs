//! Shared Review and Plan Review decorations. Keep stripes inside the
//! measured source band, independent of the height of the notes below it.
use opencode_plugin_runtime::theme::srgb_rgba8;
use opencode_ui::palette::Pal;
use rune::{Color, El, Shadow, el};

pub(crate) const INSET: f32 = 2.;
pub(crate) const RADIUS: f32 = 8.;

pub(crate) fn blue(p: &Pal) -> Color {
    if p.forced {
        p.text
    } else if p.dark {
        srgb_rgba8([108, 215, 255, 255])
    } else {
        srgb_rgba8([0, 105, 159, 255])
    }
}

pub(crate) fn card(p: &Pal, active: bool, ink: Color, card: El) -> El {
    let glow = |color, blur, spread| Shadow {
        color,
        blur,
        spread,
        ..Shadow::default()
    };
    if p.forced {
        return card.box_shadow(glow(p.text, 0., 1.5));
    }
    if !active {
        return card.box_shadow(glow(ink.alpha(0.42), 0., 0.9));
    }
    card.box_shadow(glow(ink.alpha(0.48), 20., 1.))
        .box_shadow(glow(ink.alpha(0.68), 7., 1.))
        .box_shadow(glow(ink, 0., 1.25))
}

#[derive(Clone, Copy)]
pub(crate) enum Mark {
    Strong(Color),
    Quiet,
}

// Rune leaves 3 pt for the bar and 8 pt before the first digit.
const EDGE: f32 = 3.;
const EDGE_WIDTH: f32 = 3.;
const BLUR: f32 = 9.;

fn rail(key: &'static str, left: f32, width: f32) -> El {
    el().key(key)
        .pin(Some(left), Some(0.), None, Some(0.))
        .w(width)
        .inert()
        .a11y_hidden()
}

// Keep the shadow's end fades outside the visible code band.
// Adjacent slices meet at full strength without bleeding into cards.
fn glow(width: f32, ink: Color, intensity: f32) -> El {
    let end = Some(-2. * BLUR);
    el().pin(Some(0.), end, None, end)
        .w(width)
        .fill(ink)
        .box_shadow(Shadow {
            color: ink.alpha(intensity),
            blur: BLUR,
            spread: 1.,
            ..Shadow::default()
        })
}

pub(crate) fn cursor_stripe(p: &Pal, active: bool, top: f32, bottom: f32) -> El {
    const WIDTH: f32 = 2.;
    // End at the number column boundary, leaving Rune's full 12 pt code padding.
    let width = if active && !p.forced {
        WIDTH + 2. * BLUR
    } else {
        WIDTH
    };
    let cursor = el()
        .key("review-cursor")
        .pin(None, Some(top), Some(WIDTH - width), Some(bottom))
        .w(width)
        .inert()
        .a11y_hidden();
    if p.forced {
        return cursor.fill(p.text);
    }
    let ink = if p.dark {
        srgb_rgba8([156, 244, 255, 255])
    } else {
        srgb_rgba8([0, 130, 157, 255])
    };
    if !active {
        return cursor.fill(ink.alpha(0.48));
    }
    // Let the glow fall toward the code, keeping the digits clear.
    cursor.clip_soft(0.).child(glow(WIDTH, ink, 1.))
}

impl Mark {
    pub(crate) fn stripe(
        self,
        p: &Pal,
        active: bool,
        (top, bottom): (f32, f32),
        leftmost: bool,
    ) -> El {
        let Self::Strong(ink) = self else {
            return rail("review-stripe", EDGE + 1., 1.).fill(blue(p).alpha(0.22));
        };
        // Only the outside gutter meets the rounded corners. The second
        // split column meets the straight top and bottom of the same outline.
        let rounded = leftmost && (top > 0. || bottom > 0.);
        let left = if rounded { EDGE - INSET } else { EDGE };
        let stripe = rail("review-stripe", left, EDGE_WIDTH);
        let stripe = if !active || p.forced {
            stripe.fill(ink.alpha(if p.forced { 1. } else { 0.48 }))
        } else {
            stripe.clip_y().child(glow(EDGE_WIDTH, ink, 0.7))
        };
        if !rounded {
            return stripe.pin(Some(left), Some(top), None, Some(bottom));
        }
        let corner = |inset| if inset > 0. { RADIUS } else { 0. };
        el().pin(Some(INSET), Some(top), None, Some(bottom))
            .w(left + EDGE_WIDTH + 2. * BLUR)
            .clip_corners([corner(top), 0., 0., corner(bottom)])
            .inert()
            .a11y_hidden()
            .child(stripe)
    }
}
