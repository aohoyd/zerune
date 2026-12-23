//! Keep the fills and text selection from packages/desktop/crates/opencode-code-view/src/diff/view.rs.
//! Pin the hunk boundary to the entire annotated row, the stripe just to its gutter.

use super::{DiffRowMeta, El, Pal, SessionReview, Side};
use opencode_plugin_runtime::theme::srgb_rgba8;
use rune::{Color, Shadow, el};
use rune_kit::diff::{DiffMode, DiffView, Hunk, LineKind};

pub(super) enum Row {
    Hunk(HunkRow),
    Comment {
        reference: Option<Side>,
        enclosing: bool,
    },
}

const INSET: f32 = 2.;
const RADIUS: f32 = 8.;

pub(super) struct HunkRow {
    first: bool,
    last: bool,
    context: bool,
}

fn blue(p: &Pal) -> Color {
    if p.forced {
        p.text
    } else if p.dark {
        srgb_rgba8([108, 215, 255, 255])
    } else {
        srgb_rgba8([0, 105, 159, 255])
    }
}

pub(super) fn card(p: &Pal, active: bool, ink: Color, card: El) -> El {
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

fn contains(h: &Hunk, meta: DiffRowMeta) -> bool {
    let within = |side, line: u32| (h.first_u64(side)..h.end_u64(side)).contains(&u64::from(line));
    meta.old_line.is_some_and(|n| within(Side::Old, n))
        || meta.new_line.is_some_and(|n| within(Side::New, n))
}

fn hunk_row(mode: DiffMode, meta: DiffRowMeta, h: &Hunk) -> Option<HunkRow> {
    let (head, tail) = h.lines.first().zip(h.lines.last())?;
    let matches = |old: Option<u32>, new: Option<u32>| {
        old.is_some() && old == meta.old_line || new.is_some() && new == meta.new_line
    };
    let first = matches(head.old, head.new);
    // rune-headless/src/diff/pairs.rs emits pairs at the removal. If the
    // final addition is paired, extra removals can extend below that pair.
    let last = if mode == DiffMode::Split && tail.kind == LineKind::Added && tail.pair.is_some() {
        meta.old_line
            .is_some_and(|n| u64::from(n) + 1 == h.end_u64(Side::Old))
    } else {
        matches(tail.old, tail.new)
    };

    Some(HunkRow {
        first,
        last,
        context: context(h, meta),
    })
}

pub(super) fn outline(p: &Pal, sr: &SessionReview, hunk: HunkRow, active: bool, mut row: El) -> El {
    let HunkRow { first, last, .. } = hunk;
    // Continue the shadow past internal joins by more than its blur kernel.
    // Each measured row clips its own slice so adjacent shadows never stack.
    let end = |cap| Some(if cap { INSET } else { -36. });
    let mut edge = el()
        .pin(Some(INSET), end(first), Some(INSET), end(last))
        .radius(RADIUS)
        .shadow_outside();
    let ink = blue(p);
    let (color, spread) = if p.forced {
        (ink, 1.5)
    } else if active {
        // Full-width rows leave only the inset for the outer glow. Carry a
        // little of it inside the edge, fading before the first glyphs.
        edge = edge
            .box_shadow(Shadow {
                color: ink.alpha(0.33),
                blur: 17.,
                spread: 1.,
                ..Shadow::default()
            })
            .box_shadow(Shadow {
                color: ink.alpha(0.2),
                blur: 9.,
                inset: true,
                ..Shadow::default()
            });
        (ink.alpha(0.93), 1.)
    } else {
        (ink.alpha(0.42), 0.9)
    };
    let slice = el()
        .key("review-outline")
        .pin(Some(0.), Some(0.), None, Some(0.))
        .w_full()
        .clip_y()
        .inert()
        .a11y_hidden()
        .child(edge.box_shadow(Shadow {
            color,
            spread,
            ..Shadow::default()
        }));
    if first || last {
        let corner = |cap| if cap { RADIUS + INSET } else { 0. };
        let (top, bottom) = (corner(first), corner(last));
        row = row.clip_corners([top, top, bottom, bottom]);
    }
    row.child(DiffView::<crate::App>::sticky_annotation(
        &sr.display().state,
        slice,
    ))
}

// Two numbers can denote one context line or a split replacement. A context
// line partitions both ordered sides at once, even around unpaired edits.
fn context(h: &Hunk, meta: DiffRowMeta) -> bool {
    let (Some(old), Some(new)) = (meta.old_line, meta.new_line) else {
        return false;
    };
    let i = h
        .lines
        .partition_point(|l| l.old.is_some_and(|n| n < old) || l.new.is_some_and(|n| n < new));
    h.lines
        .get(i)
        .is_some_and(|l| l.old == Some(old) && l.new == Some(new))
}

impl Row {
    pub(super) fn resolve(sr: &SessionReview, meta: DiffRowMeta) -> Option<Self> {
        let path = sr.selected_path()?;
        if sr.display().files().get(meta.file)?.path() != path {
            return None;
        }
        let source = sr.selected_source_hunk().and_then(|(file, index)| {
            let file = sr.diffs.files().get(file).filter(|f| f.path() == path)?;
            file.hunks.get(index).filter(|h| contains(h, meta))
        });
        let Some((side, start, end)) = sr.selected_range() else {
            return hunk_row(sr.display().mode(), meta, source?).map(Self::Hunk);
        };
        let number = match side {
            Side::Old => meta.old_line,
            Side::New => meta.new_line,
        };
        let reference = number.filter(|n| (start..=end).contains(n)).map(|_| side);
        let enclosing = source.is_some();
        (reference.is_some() || enclosing).then_some(Self::Comment {
            reference,
            enclosing,
        })
    }

    fn marks(&self, p: &Pal, meta: DiffRowMeta) -> (Option<Mark>, Option<Mark>) {
        // The rounded outline already spans the hunk's unchanged lines.
        if matches!(self, Self::Hunk(h) if h.context) {
            return (None, None);
        }
        let mark = |side| match self {
            Self::Hunk(_) => Some(Mark::Strong(match side {
                _ if p.forced => p.text,
                Side::Old => p.diff.del_text,
                Side::New => p.diff.add_text,
            })),
            Self::Comment {
                reference: Some(at),
                ..
            } if *at == side => Some(Mark::Strong(blue(p))),
            Self::Comment {
                enclosing: true, ..
            } => Some(Mark::Quiet),
            _ => None,
        };
        (
            meta.old_line.and_then(|_| mark(Side::Old)),
            meta.new_line.and_then(|_| mark(Side::New)),
        )
    }
}

pub(super) fn gutter(
    p: &Pal,
    meta: DiffRowMeta,
    selected: Option<&Row>,
    cursor: Option<Side>,
    active: bool,
    code: &mut El,
) {
    let (old, new) = selected.map_or((None, None), |row| row.marks(p, meta));
    if old.is_none() && new.is_none() && cursor.is_none() {
        return;
    }
    // A card below the code owns the bottom of the outline on annotated rows.
    let insets = match selected {
        Some(Row::Hunk(h)) => (
            if h.first { INSET } else { 0. },
            if h.last && code.key_ref() != Some("line") {
                INSET
            } else {
                0.
            },
        ),
        _ => (0., 0.),
    };
    // rune-kit-core/src/diff/view/rows.rs outlines the whole unified row
    // or just the active split half. Keep its fill and move only the cue.
    code.expand_memo();
    for (index, cell) in code.children.iter_mut().enumerate() {
        let (stripe, current) = match cell.key_ref() {
            Some("gutter") => {
                number(cell, "no", old, p, active, None);
                number(cell, "nn", new, p, active, cursor.map(|_| insets));
                let stripe = match new {
                    Some(Mark::Strong(_)) => new,
                    _ => old.or(new),
                };
                (stripe, cursor.is_some())
            }
            Some("old") => {
                let current = cursor == Some(Side::Old);
                number(cell, "n", old, p, active, current.then_some(insets));
                (old, current)
            }
            Some("new") => {
                let current = cursor == Some(Side::New);
                number(cell, "n", new, p, active, current.then_some(insets));
                (new, current)
            }
            _ => continue,
        };
        // A glowing change or comment range replaces Rune's bar. The cursor
        // has its own slot and never changes the bar or the line number.
        if matches!(stripe, Some(Mark::Strong(_)))
            && let Some(bar) = cell
                .children
                .iter_mut()
                .find(|c| c.key_ref() == Some("bar"))
        {
            *bar = std::mem::replace(bar, el()).fill(Color::TRANSPARENT);
        }
        if let Some(mark) = stripe {
            *cell = std::mem::replace(cell, el()).child(mark.stripe(p, active, insets, index == 0));
        }
        if current {
            *cell = std::mem::replace(cell, el()).outline(0., 0., Color::TRANSPARENT);
        }
    }
    if cursor.is_some() {
        *code = std::mem::replace(code, el()).outline(0., 0., Color::TRANSPARENT);
    }
}

#[derive(Clone, Copy)]
enum Mark {
    Strong(Color),
    Quiet,
}

fn number(
    cell: &mut El,
    key: &str,
    mark: Option<Mark>,
    p: &Pal,
    active: bool,
    cursor: Option<(f32, f32)>,
) {
    if mark.is_none() && cursor.is_none() {
        return;
    }
    let Some(slot) = cell.children.iter_mut().find(|c| c.key_ref() == Some(key)) else {
        return;
    };
    if let Some(mark) = mark
        && let Some(glyph) = slot.children.first_mut()
    {
        let ink = match mark {
            Mark::Strong(ink) if active => ink,
            _ => p.faint,
        };
        *glyph = std::mem::replace(glyph, el()).color(ink);
    }
    // The last number slot stretches across wrapped lines, even when its
    // glyph is blank (a deletion in unified view). It sticks with the gutter.
    if let Some((top, bottom)) = cursor {
        *slot = std::mem::replace(slot, el()).child(cursor_stripe(p, active, top, bottom));
    }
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

fn cursor_stripe(p: &Pal, active: bool, top: f32, bottom: f32) -> El {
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
    fn stripe(self, p: &Pal, active: bool, (top, bottom): (f32, f32), leftmost: bool) -> El {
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
