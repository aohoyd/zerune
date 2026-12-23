//! Compare the same shadow clipped per line and across a run of added lines.
use super::{LABEL, MONO, SMALL, State, Style, glow, rounded_hunk, select};
use opencode_ui::palette::Pal;
use rune::{Color, El, col, el, row, text};

const HEIGHT: f32 = 24.;
const LINES: [&str; 10] = [
    "",
    "// matchesScope checks the path.",
    "// A deny rule wins over an allow.",
    "//",
    "// Check each scope in order.",
    "fn matches_scope(path: &str) {",
    "    for scope in scopes() {",
    "        check(scope, path);",
    "    }",
    "}",
];

#[derive(Clone, Copy)]
enum Paint {
    PerLine,
    Continuous,
}

pub(super) fn compare(grid: El, p: &Pal, target: State) -> El {
    grid.child(panel(p, target, Paint::PerLine, "Current"))
        .child(panel(p, target, Paint::Continuous, "Continuous"))
}

fn stripe(ink: Color) -> El {
    let light = glow(el().w_full().h_full().fill(ink), ink.alpha(0.7), 9., 1.);
    el().w(3.)
        .pin(Some(5.), Some(0.), None, Some(0.))
        .clip_y()
        .inert()
        .child(light)
}

fn panel(p: &Pal, target: State, paint: Paint, label: &'static str) -> El {
    let ink = match target {
        State::Hunk => p.diff.add_text,
        State::Comment => Style::Ice.ink(p),
    };
    let mut run = col().w_full();
    for (i, code) in LINES.iter().enumerate() {
        let line = row()
            .key(format!("line-{i}"))
            .w_full()
            .h(HEIGHT)
            .center_y()
            .fill(p.diff.add_row)
            .child(el().w(3.).h_full().fill(p.diff.add_bar))
            .child(
                el().w(73.)
                    .pr(11.)
                    .justify_end()
                    .child(text((27 + i).to_string()).font(MONO).color(ink)),
            )
            .child(
                text((*code).to_owned())
                    .font(MONO)
                    .color(if code.starts_with("//") {
                        p.muted
                    } else {
                        p.text
                    })
                    .truncate_fade(),
            );
        run = run.child(match paint {
            Paint::PerLine => line.child(stripe(ink)),
            Paint::Continuous => line,
        });
    }
    if matches!(paint, Paint::Continuous) {
        run = run.child(stripe(ink));
    }
    let note = col()
        .key("comment")
        .grow(1.)
        .min_w(0.)
        .radius(8.)
        .px(12.)
        .py(9.)
        .gap(4.)
        .fill(p.layer1)
        .child(text("You   ·   27–36").font(SMALL).color(p.info))
        .child(
            text("Which scope takes precedence?")
                .font(LABEL)
                .color(p.text)
                .wrap(),
        );
    let card = if target == State::Comment {
        let color = crate::line_comments::card::you_ink(p);
        let note = glow(note, color.alpha(0.48), 20., 1.);
        glow(glow(note, color.alpha(0.68), 7., 1.), color, 0., 1.25)
    } else {
        note.box_shadow(Pal::ring_out(p.border))
    };
    let body = col()
        .w_full()
        .fill(p.code_bg)
        .py(14.)
        .child(select(run, State::Hunk))
        .child(
            row()
                .w_full()
                .pl(51.)
                .pr(16.)
                .pt(14.)
                .child(select(card, State::Comment)),
        );
    let body = rounded_hunk(body);
    col()
        .key(label)
        .w(340.)
        .min_w(315.)
        .grow(1.)
        .shrink()
        .gap(12.)
        .child(text(label).font(LABEL).color(p.text))
        .child(if target == State::Hunk {
            Style::Ice.edge(p, body, false)
        } else {
            body
        })
}
