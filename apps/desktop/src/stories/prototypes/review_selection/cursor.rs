//! Two views of one local patch. Keep the target and cursor in sync across both.
use super::{LABEL, SMALL, State as Target, Style, glow, rounded_hunk, select};
use crate::{App, line_comments::card};
use opencode_kernel::Slot;
use opencode_plugin_runtime::theme::srgb_rgba8;
use opencode_ui::palette::Pal;
use rune::{Color, El, Key, KeyEvent, TextStyle, Tx, col, el, row, spacer, text};

const FONT: TextStyle = TextStyle::new(13., 440.).mono().lh(24.);
const PATCH: &[(&str, &str, &str)] = &[
    ("104", "104", "async function retry(attempt: number) {"),
    ("105", "", "  const waitTime = 1000"),
    ("", "105", "  const delay = backoff(attempt)"),
    ("", "106", "  const waitTime = delay + jitter()"),
    (
        "",
        "107",
        "  logger.debug(\"Retry scheduled\", { attempt, delay, waitTime })",
    ),
    ("106", "108", "  await sleep(waitTime)"),
    ("107", "109", "}"),
];

static CURSOR: Slot<State> = Slot::new();
#[derive(Default)]
enum State {
    #[default]
    Initial,
    Line(usize),
}
impl State {
    fn index(&self) -> usize {
        match self {
            Self::Initial => 3,
            Self::Line(i) => *i,
        }
    }
}

enum Event {
    Reset,
    Click(usize),
    Move(isize),
}
fn step(state: &mut State, event: Event) {
    *state = match event {
        Event::Reset => State::Initial,
        Event::Click(i) => State::Line(i),
        Event::Move(delta) => State::Line(
            state
                .index()
                .saturating_add_signed(delta)
                .min(PATCH.len() - 1),
        ),
    }
}
pub(super) fn reset(s: &mut App) {
    step(s.kernel.slots.get_or_default(&CURSOR), Event::Reset);
}
pub(super) fn key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.mods != rune::Mods::default() {
        return false;
    }
    let event = match &ev.key {
        Key::Up => Event::Move(-1),
        Key::Down => Event::Move(1),
        Key::Text(k) if k == "r" => {
            super::setup(s);
            tx.instant();
            return true;
        }
        _ => return false,
    };
    step(s.kernel.slots.get_mut(&CURSOR), event);
    tx.instant();
    true
}

// Same geometry as packages/desktop/crates/opencode-code-view/src/diff/view.rs
// and Rune's unified gutter for a three-digit file. Only the cursor moves.
const NUM: f32 = 40.;
const CODE: f32 = 3. + 2. * NUM + 12.;
fn stripe(p: &Pal, left: f32, ink: Color, cursor: bool) -> El {
    let width = if cursor { 2. } else { 3. };
    let rail = el()
        .pin(Some(left), Some(0.), None, Some(0.))
        .w(width)
        .inert()
        .a11y_hidden();
    if p.forced {
        return rail.fill(p.text);
    }
    let light = el()
        .pin(Some(0.), Some(-18.), None, Some(-18.))
        .w(width)
        .fill(ink);
    if cursor {
        rail.w(20.).clip_soft(0.).child(glow(light, ink, 9., 1.))
    } else {
        rail.clip_y().child(glow(light, ink.alpha(0.7), 9., 1.))
    }
}

fn panel(p: &Pal, target: Target, current: usize, title: &'static str, left: f32) -> El {
    let blue = Style::Ice.ink(p);
    let cyan = if p.dark {
        srgb_rgba8([156, 244, 255, 255])
    } else {
        srgb_rgba8([0, 130, 157, 255])
    };
    let mut body = col().w_full().fill(p.code_bg);
    for (i, &(old, new, code)) in PATCH.iter().enumerate() {
        let (bg, number, edge) = match (old, new) {
            ("", _) => (p.diff.add_row, p.diff.add_text, Some(p.diff.add_bar)),
            (_, "") => (p.diff.del_row, p.diff.del_text, Some(p.diff.del_bar)),
            _ => (p.code_bg, p.faint, None),
        };
        let referenced = target == Target::Comment && (2..=4).contains(&i);
        let ink = if referenced {
            blue
        } else if target == Target::Comment {
            p.faint
        } else {
            number
        };
        let num = |n: &'static str| {
            row()
                .w(NUM)
                .pr(8.)
                .justify_end()
                .child(text(n).font(FONT).color(ink))
        };
        let mut line = row()
            .key(format!("line-{i}"))
            .w_full()
            .items_start()
            .fill(if i == current {
                p.diff.hover
            } else if referenced {
                p.diff.selected
            } else {
                bg
            })
            .pl(3.)
            .pr(10.)
            .child(num(old))
            .child(num(new))
            .child(
                col()
                    .grow(1.)
                    .min_w(0.)
                    .pl(12.)
                    .child(text(code).font(FONT).color(p.text).wrap()),
            );
        if referenced || (target == Target::Hunk && edge.is_some()) {
            line = line.child(stripe(p, 3., ink, false));
        } else if target == Target::Comment {
            if let Some(color) = edge {
                line = line.child(
                    el().pin(Some(0.), Some(0.), None, Some(0.))
                        .w(3.)
                        .fill(color),
                );
            }
            line = line.child(
                el().pin(Some(4.), Some(0.), None, Some(0.))
                    .w(1.)
                    .fill(blue.alpha(0.22)),
            );
        }
        if i == current {
            line = line.child(stripe(p, left, cyan, true));
        }
        body = body.child(line.role("button").focusable(true).on_press(
            move |s: &mut App, tx: &mut Tx| {
                step(s.kernel.slots.get_mut(&CURSOR), Event::Click(i));
                tx.instant();
            },
        ));
        if i == 4 {
            let note = card::local(p, "retry-note".into(), card::meta(p, "105–107")).child(
                card::body(p, "Should we cap the delay after adding jitter?".into()),
            );
            let note = if target == Target::Comment {
                let ink = card::you_ink(p);
                let halo = glow(note, ink.alpha(0.48), 20., 1.);
                glow(glow(halo, ink.alpha(0.68), 7., 1.), ink, 0., 1.25)
            } else {
                note
            };
            body = body.child(
                row()
                    .w_full()
                    .pl(CODE)
                    .pr(16.)
                    .py(13.)
                    .child(select(note, Target::Comment)),
            );
        }
    }
    let body = rounded_hunk(body);
    col()
        .key(title)
        .w(395.)
        .min_w(316.)
        .shrink()
        .grow(1.)
        .gap(14.)
        .child(
            row()
                .w_full()
                .center_y()
                .child(text(title).font(LABEL).color(p.text))
                .child(spacer())
                .child(text("retry.ts").font(SMALL).color(p.muted)),
        )
        .child(if target == Target::Hunk {
            Style::Ice.edge(p, body, false)
        } else {
            body
        })
}

pub(super) fn compare(grid: El, s: &App, p: &Pal, target: Target) -> El {
    let line = s.kernel.slots.get(&CURSOR).index();
    grid.child(panel(p, target, line, "A   Beside the diff edge", 8.))
        .child(panel(p, target, line, "B   Before the code", CODE - 14.))
}
