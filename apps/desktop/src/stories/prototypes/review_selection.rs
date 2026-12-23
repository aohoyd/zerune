//! Review selection studies. The sample patch and comment stay local to the playground.
mod cursor;
mod interactive;
mod stripe;
use crate::{
    App,
    stories::{Story, replay, stage},
};
use opencode_kernel::Slot;
use opencode_plugin_runtime::theme::srgb_rgba8;
use opencode_ui::palette::Pal;
use rune::{Color, El, Shadow, TextStyle, Tx, col, el, row, spacer, text};

rune_register::register!(crate::stories::STORY_LIST: Story = [
    Story {
        path: "Prototypes/Review selection",
        scene: |s| { setup(s); stage(s, view); },
        knobs: &[],
        keys: &[replay(|s, _| setup(s))],
        variants: &[("Comment", 0), ("Hunk", 1), ("Gutter glow", 2), ("Cursor position", 3)],
    },
]);

static TARGET: Slot<State> = Slot::new();
#[derive(Clone, Copy, Default, PartialEq)]
enum State {
    #[default]
    Comment,
    Hunk,
}
#[derive(Clone, Copy)]
enum Event {
    Select(State),
    Reset(usize),
}
fn step(state: &mut State, event: Event) {
    *state = match event {
        Event::Reset(1 | 2) => State::Hunk,
        Event::Reset(_) => State::Comment,
        Event::Select(next) => next,
    };
}
fn setup(s: &mut App) {
    let v = *s.fixture_run.variant;
    if v == 3 {
        cursor::reset(s);
    }
    step(s.kernel.slots.get_or_default(&TARGET), Event::Reset(v));
}
fn select(node: El, target: State) -> El {
    node.role("button")
        .focusable(true)
        .on_press(move |s: &mut App, tx: &mut Tx| {
            step(s.kernel.slots.get_mut(&TARGET), Event::Select(target));
            tx.instant();
        })
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Rail,
    Frame,
    Ice,
    Lamp,
}
const MONO: TextStyle = TextStyle::new(13., 440.).mono().lh(20.);
const LABEL: TextStyle = TextStyle::new(13., 560.).lh(18.);
const SMALL: TextStyle = TextStyle::new(12., 460.).lh(17.);
const RADIUS: f32 = 8.;

fn rounded_hunk(body: El) -> El {
    // Clip the row backgrounds inside the outline, leaving its glow outside.
    col()
        .w_full()
        .radius(RADIUS)
        .child(body.clip_rounded(RADIUS))
}

fn glow(node: El, color: Color, blur: f32, spread: f32) -> El {
    node.box_shadow(Shadow {
        color,
        blur,
        spread,
        ..Shadow::default()
    })
}
impl Style {
    fn ink(self, p: &Pal) -> Color {
        if p.forced {
            return p.text;
        }
        match (self, p.dark) {
            (Self::Lamp, true) => srgb_rgba8([255, 183, 99, 255]),
            (Self::Lamp, false) => srgb_rgba8([175, 82, 12, 255]),
            (Self::Ice, true) => srgb_rgba8([108, 215, 255, 255]),
            (Self::Ice, false) => srgb_rgba8([0, 105, 159, 255]),
            _ => p.interactive,
        }
    }

    fn panel(self, p: &Pal, target: State) -> El {
        let (key, title) = match self {
            Self::Rail => ("A", "Gutter"),
            Self::Frame => ("B", "Outline"),
            Self::Ice => ("C", "Edge glow"),
            Self::Lamp => ("D", "Point light"),
        };
        let ink = self.ink(p);
        let hunk = target == State::Hunk;
        let heading = row()
            .w_full()
            .center_y()
            .gap(9.)
            .px(10.)
            .h(34.)
            .child(text(key).font(MONO).color(ink))
            .child(text(title).font(LABEL).color(p.text))
            .child(spacer())
            .child(text("src/worker.rs").font(SMALL).color(p.muted));
        let mut patch = col().w_full().fill(p.code_bg);
        // Same hunk and same two-line comment in every study.
        for (i, (num, code)) in [
            ("40", "  fn run() {"),
            ("41", "      prepare();"),
            ("42", "−     execute()?;"),
            ("42", "+     let result = execute();"),
            ("43", "+     cleanup();"),
            ("44", "+     result?;"),
            ("45", "  }"),
        ]
        .into_iter()
        .enumerate()
        {
            let change = (2..=5).contains(&i);
            let referenced = (3..=4).contains(&i);
            let strong = if hunk { change } else { referenced };
            let (bg, sign) = match i {
                2 => (p.diff.del_row, p.diff.del_text),
                3..=5 => (p.diff.add_row, p.diff.add_text),
                _ => (p.code_bg, ink),
            };
            let ink = if hunk && self == Self::Ice && !p.forced {
                sign
            } else {
                ink
            };
            let mut rail = el().w(if strong { 3. } else { 1. }).h(20.).fill(if strong {
                ink
            } else {
                ink.alpha(if hunk { 0.52 } else { 0.24 })
            });
            if strong && self == Self::Ice && !p.forced {
                rail = glow(rail, ink.alpha(0.7), 9., 1.);
            }
            let line = row()
                .key(format!("line-{i}"))
                .w_full()
                .h(20.)
                .center_y()
                .fill(bg)
                .child(el().w(9.).center().child(rail))
                .child(
                    text(num)
                        .font(MONO)
                        .w(29.)
                        .color(if strong { ink } else { p.faint }),
                )
                .child(
                    text(code)
                        .font(MONO)
                        .color(p.syntax.parameter)
                        .truncate_fade(),
                );
            patch = patch.child(select(line, State::Hunk));
            if i == 4 {
                let mut note = col()
                    .key("note")
                    .grow(1.)
                    .min_w(0.)
                    .radius(7.)
                    .fill(p.layer1)
                    .px(11.)
                    .py(8.)
                    .gap(3.)
                    .child(
                        row()
                            .w_full()
                            .gap(7.)
                            .center_y()
                            .child(text("Alex").font(LABEL).color(p.text))
                            .child(text("42–43").font(SMALL).color(p.muted))
                            .child(spacer())
                            .child(text("···").font(LABEL).color(p.muted)),
                    )
                    .child(
                        text("Can cleanup fail too?")
                            .font(TextStyle::new(13., 440.).lh(19.))
                            .color(p.text)
                            .wrap(),
                    );
                note = if hunk {
                    note.box_shadow(Pal::ring_out(p.border))
                } else {
                    self.edge(p, note, true)
                };
                patch = patch.child(
                    row()
                        .w_full()
                        .pl(38.)
                        .pr(13.)
                        .py(11.)
                        .child(select(note, State::Comment)),
                );
            }
        }
        let mut patch = rounded_hunk(patch);
        if hunk {
            patch = self.edge(p, patch, false);
        }
        col()
            .key(key)
            .w(340.)
            .grow(1.)
            .shrink()
            .min_w(330.)
            .gap(6.)
            .child(heading)
            .child(patch)
    }

    fn edge(self, p: &Pal, node: El, card: bool) -> El {
        let color = self.ink(p);
        match self {
            Self::Rail if !card => node,
            Self::Rail => {
                node.fill(color.alpha(0.10))
                    .child(el().w(3.).radius(1.5).fill(color).pin(
                        Some(0.),
                        Some(6.),
                        None,
                        Some(6.),
                    ))
            }
            Self::Ice if !p.forced => {
                let node = glow(node, color.alpha(0.33), 17., 1.);
                glow(node, color.alpha(0.93), 0., 1.)
            }
            Self::Lamp if !p.forced => {
                // Approximate the warm light in anomalyco/rune demo/light/chat.png.
                let lamp = el()
                    .size(6., 6.)
                    .radius(3.)
                    .fill(srgb_rgba8([255, 245, 206, 255]));
                let lamp = glow(glow(lamp, color, 9., 2.), color.alpha(0.55), 32., 7.);
                glow(node, color.alpha(0.64), 0., 0.8)
                    .child(lamp.absolute(-3., if card { 24. } else { 69. }))
            }
            _ => glow(node, color, 0., 1.),
        }
    }
}

fn view(s: &App, p: &Pal) -> El {
    let target = *s.kernel.slots.get(&TARGET);
    let comparing = *s.fixture_run.variant == 3;
    let mut bar = row()
        .w_full()
        .center_y()
        .gap(4.)
        .px(16.)
        .py(10.)
        .child(if comparing {
            text("Click a line, then use ↑ or ↓ to move both cursors.")
                .font(SMALL)
                .color(p.muted)
                .shrink()
                .wrap()
        } else {
            text("Selection").font(LABEL).color(p.text)
        })
        .child(spacer());
    for (name, t) in [("Hunk", State::Hunk), ("Comment", State::Comment)] {
        let button = row()
            .key(name)
            .px(12.)
            .py(5.)
            .radius(6.)
            .hover(p.hover)
            .fill(if t == target { p.pressed } else { p.bg_base })
            .child(
                text(name)
                    .font(LABEL)
                    .color(if t == target { p.text } else { p.muted }),
            );
        bar = bar.child(select(button, t));
    }
    let mut grid = row()
        .w_full()
        .max_w(1060.)
        .flex_wrap()
        .gap(25.)
        .padding(20.);
    if comparing {
        grid = cursor::compare(grid, s, p, target);
    } else if *s.fixture_run.variant == 2 {
        grid = stripe::compare(grid, p, target);
    } else {
        for style in [Style::Rail, Style::Frame, Style::Ice, Style::Lamp] {
            grid = grid.child(style.panel(p, target));
        }
    }
    let viewport = session_view::scroller::scroller("selection-studies").build::<App>(
        p,
        col().w_full().grow(1.).min_h(0.),
        col().w_full().center().child(grid),
    );
    let stage = col()
        .w_full()
        .h_full()
        .fill(p.bg_base)
        .child(bar)
        .child(viewport);
    if comparing {
        stage.on_key(cursor::key)
    } else {
        stage
    }
}
