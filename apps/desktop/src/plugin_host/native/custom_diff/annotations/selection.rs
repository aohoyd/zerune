//! Keep the fills and text selection from packages/desktop/crates/opencode-code-view/src/diff/view.rs.
//! Pin the hunk boundary to the entire annotated row, the stripe just to its gutter.

use super::{DiffRowMeta, El, Pal, SessionReview, Side};
use opencode_plugin_runtime::theme::srgb_rgba8;
use rune::{Color, Shadow, el};
use rune_kit::diff::{DiffMode, DiffView, Hunk, LineKind};

pub(super) enum Row<'a> {
    Hunk(&'a Hunk),
    Comment {
        reference: Option<Side>,
        enclosing: bool,
    },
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

pub(super) fn outline(
    p: &Pal,
    sr: &SessionReview,
    meta: DiffRowMeta,
    h: &Hunk,
    active: bool,
    mut row: El,
) -> El {
    let doc = sr.display();
    let Some((head, tail)) = h.lines.first().zip(h.lines.last()) else {
        return row;
    };
    let matches = |old: Option<u32>, new: Option<u32>| {
        old.is_some() && old == meta.old_line || new.is_some() && new == meta.new_line
    };
    let first = matches(head.old, head.new);
    // rune-headless/src/diff/pairs.rs emits pairs at the removal. If the
    // final addition is paired, extra removals can extend below that pair.
    let last =
        if doc.mode() == DiffMode::Split && tail.kind == LineKind::Added && tail.pair.is_some() {
            meta.old_line
                .is_some_and(|n| u64::from(n) + 1 == h.end_u64(Side::Old))
        } else {
            matches(tail.old, tail.new)
        };

    // Continue the shadow past internal joins by more than its blur kernel.
    // Each measured row clips its own slice so adjacent shadows never stack.
    const RADIUS: f32 = 8.;
    const INSET: f32 = 2.;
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
    row.child(DiffView::<crate::App>::sticky_annotation(&doc.state, slice))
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

impl<'a> Row<'a> {
    pub(super) fn resolve(sr: &'a SessionReview, meta: DiffRowMeta) -> Option<Self> {
        let path = sr.selected_path()?;
        if sr.display().files().get(meta.file)?.path() != path {
            return None;
        }
        let source = sr.selected_source_hunk().and_then(|(file, index)| {
            let file = sr.diffs.files().get(file).filter(|f| f.path() == path)?;
            file.hunks.get(index).filter(|h| contains(h, meta))
        });
        let Some((side, start, end)) = sr.selected_range() else {
            return source.map(Self::Hunk);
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
        if matches!(self, Self::Hunk(h) if context(h, meta)) {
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
    selected: Option<&Row<'_>>,
    cursor: Option<Side>,
    active: bool,
    code: &mut El,
) {
    let accent = blue(p);
    let (old, new) = selected.map_or((None, None), |row| row.marks(p, meta));
    if old.is_none() && new.is_none() && cursor.is_none() {
        return;
    }
    // rune-kit-core/src/diff/view/rows.rs outlines the whole unified row
    // or just the active split half. Keep its fill and move only the cue.
    code.expand_memo();
    for cell in &mut code.children {
        let (stripe, current) = match cell.key_ref() {
            Some("gutter") => {
                number(cell, "no", old, p, active);
                number(cell, "nn", new, p, active);
                let stripe = match new {
                    Some(Mark::Strong(_)) => new,
                    _ => old.or(new),
                };
                (stripe, cursor.is_some())
            }
            Some("old") => {
                number(cell, "n", old, p, active);
                (old, cursor == Some(Side::Old))
            }
            Some("new") => {
                number(cell, "n", new, p, active);
                (new, cursor == Some(Side::New))
            }
            _ => continue,
        };
        let stripe = if current {
            Some(Mark::Strong(accent))
        } else {
            stripe
        };
        if let Some(mark) = stripe {
            // Rune's bar sits under the outline. Keep its width so numbers
            // stay aligned, but draw only the glowing stripe inside the hunk.
            if matches!(selected, Some(Row::Hunk(_)))
                && let Some(bar) = cell.children.iter_mut().find(|c| c.key_ref() == Some("bar"))
            {
                *bar = std::mem::replace(bar, el()).fill(Color::TRANSPARENT);
            }
            let mut node = std::mem::replace(cell, el());
            if current {
                node = node.outline(0., 0., accent.alpha(0.));
            }
            *cell = node.child(mark.stripe(accent, active, p.forced));
        }
    }
    if cursor.is_some() {
        *code = std::mem::replace(code, el()).outline(0., 0., accent.alpha(0.));
    }
}

#[derive(Clone, Copy)]
enum Mark {
    Strong(Color),
    Quiet,
}

fn number(cell: &mut El, key: &str, mark: Option<Mark>, p: &Pal, active: bool) {
    let Some(mark) = mark else { return };
    let Some(glyph) = cell
        .children
        .iter_mut()
        .find(|c| c.key_ref() == Some(key))
        .and_then(|c| c.children.first_mut())
    else {
        return;
    };
    let ink = match mark {
        Mark::Strong(ink) if active => ink,
        _ => p.faint,
    };
    *glyph = std::mem::replace(glyph, el()).color(ink);
}

impl Mark {
    fn stripe(self, accent: Color, active: bool, forced: bool) -> El {
        // Use the padding after Rune's own 3 pt change / comment marker.
        // Pin both ends to the code band, clipping the blur before any cards.
        let rail = el().key("review-stripe").a11y_hidden();
        match self {
            Self::Quiet => rail
                .pin(Some(6.), Some(0.), None, Some(0.))
                .w(1.)
                .fill(accent.alpha(0.22)),
            Self::Strong(ink) => {
                let rail = rail.pin(Some(5.), Some(0.), None, Some(0.)).w(3.);
                if !active || forced {
                    return rail.fill(ink.alpha(if forced { 1. } else { 0.48 }));
                }
                // Keep the shadow's end fades outside the visible code band.
                // Adjacent slices meet at full strength without bleeding into cards.
                const BLUR: f32 = 9.;
                let end = Some(-2. * BLUR);
                rail.clip_y()
                    .child(
                        el().pin(Some(0.), end, Some(0.), end)
                            .fill(ink)
                            .box_shadow(Shadow {
                                color: ink.alpha(0.7),
                                blur: BLUR,
                                spread: 1.,
                                ..Shadow::default()
                            }),
                    )
            }
        }
    }
}
