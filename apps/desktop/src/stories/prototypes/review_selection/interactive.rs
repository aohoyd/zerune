//! Try the edge glow on a unified patch. All navigation stays in the story.
use super::{LABEL, MONO, SMALL, Style, glow, rounded_hunk};
use crate::{
    App,
    line_comments::card,
    stories::{Story, Trigger, replay, stage},
};
use opencode_kernel::Slot;
use opencode_ui::palette::Pal;
use rune::{El, Tx, col, el, row, spacer, text};

rune_register::register!(crate::stories::STORY_LIST: Story = [
    Story {
        path: "Prototypes/Review glow",
        scene: |s| { setup(s); stage(s, view); },
        knobs: &[],
        keys: &[
            replay(|s,tx| reset(s,tx)),
            Trigger::key('c', "Cards / diff", |s,tx| dispatch(s,tx,Event::Cards)),
            Trigger::key('l', "Next hunk", |s,tx| dispatch(s,tx,Event::Hunk(1))),
            Trigger::key('h', "Previous hunk", |s,tx| dispatch(s,tx,Event::Hunk(-1))),
            Trigger::key('n', "Next comment", |s,tx| dispatch(s,tx,Event::Note(1))),
            Trigger::key('p', "Previous comment", |s,tx| dispatch(s,tx,Event::Note(-1))),
            Trigger::key('f', "Chat / review focus", |s,tx| dispatch(s,tx,Event::Focus)),
        ],
        variants: &[("Hunk",0),("Comment",1),("Card gallery",2)],
    },
]);

struct Patch {
    old: usize,
    new: usize,
    lines: &'static [&'static str],
}
const PATCHES: &[Patch] = &[
    Patch {
        old: 40,
        new: 40,
        lines: &[
            " fn run(job: Job) -> Result<()> {",
            "     prepare(&job)?;",
            "-    execute(job)?;",
            "+    let result = execute(job);",
            "+    cleanup();",
            "+    result?;",
            "     Ok(())",
            " }",
        ],
    },
    Patch {
        old: 73,
        new: 75,
        lines: &[
            " fn retry(attempt: u32) -> Duration {",
            "-    Duration::from_secs(2)",
            "+    let delay = 1 << attempt.min(5);",
            "+    Duration::from_secs(delay)",
            " }",
        ],
    },
    Patch {
        old: 106,
        new: 109,
        lines: &[
            " fn stop(worker: Worker) -> Result<()> {",
            "-    worker.abort();",
            "+    worker.drain()?;",
            "+    worker.join()?;",
            "     Ok(())",
            " }",
        ],
    },
];
enum Kind {
    Local,
    P1,
    P2,
    P3,
    GitLab,
    GitHub,
}
struct Note {
    patch: usize,
    first: usize,
    last: usize,
    kind: Kind,
    body: &'static str,
}
const NOTES: &[Note] = &[
    Note {
        patch: 0,
        first: 42,
        last: 43,
        kind: Kind::Local,
        body: "Can cleanup fail too?",
    },
    Note {
        patch: 0,
        first: 44,
        last: 44,
        kind: Kind::P1,
        body: "A failed job still runs cleanup. Keep the input until the retry succeeds.",
    },
    Note {
        patch: 1,
        first: 76,
        last: 77,
        kind: Kind::P2,
        body: "Should we add jitter so workers don’t all retry at once?",
    },
    Note {
        patch: 1,
        first: 77,
        last: 77,
        kind: Kind::P3,
        body: "Name the delay in seconds so the unit is clear at the call site.",
    },
    Note {
        patch: 2,
        first: 110,
        last: 110,
        kind: Kind::GitLab,
        body: "How long can drain block during shutdown?",
    },
    Note {
        patch: 2,
        first: 111,
        last: 111,
        kind: Kind::GitHub,
        body: "Should we still join the worker if draining fails?",
    },
];

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Hunk(usize),
    Note(usize),
}
impl Target {
    fn patch(self) -> usize {
        match self {
            Self::Hunk(i) => i,
            Self::Note(i) => NOTES[i].patch,
        }
    }
    fn key(self) -> String {
        match self {
            Self::Hunk(i) => format!("worker-{i}"),
            Self::Note(i) => format!("thread-{i}"),
        }
    }
}
enum State {
    Cards(usize),
    Review(Target),
    Chat(Target),
}
impl Default for State {
    fn default() -> Self {
        Self::Review(Target::Hunk(0))
    }
}
impl State {
    fn target(&self) -> Target {
        match self {
            Self::Review(t) | Self::Chat(t) => *t,
            Self::Cards(i) => Target::Note(*i),
        }
    }
}
static SELECTION: Slot<State> = Slot::new();
#[derive(Clone, Copy)]
enum Event {
    Reset(usize),
    Cards,
    Select(Target),
    Hunk(isize),
    Note(isize),
    Focus,
}
fn step(state: &mut State, event: Event) -> Option<Target> {
    let current = state.target();
    let next = match event {
        Event::Reset(variant) => {
            *state = match variant {
                2 => State::Cards(0),
                1 => State::Review(Target::Note(0)),
                _ => State::default(),
            };
            return Some(state.target());
        }
        Event::Cards => {
            *state = match state {
                State::Cards(i) => State::Review(Target::Note(*i)),
                _ => State::Cards(match current {
                    Target::Note(i) => i,
                    Target::Hunk(i) => NOTES.partition_point(|n| n.patch < i),
                }),
            };
            return Some(state.target());
        }
        Event::Focus => {
            *state = match state {
                State::Cards(_) => return None,
                State::Review(t) => State::Chat(*t),
                State::Chat(t) => State::Review(*t),
            };
            return None;
        }
        Event::Select(t) => t,
        Event::Hunk(d) => {
            Target::Hunk((current.patch() as isize + d).rem_euclid(PATCHES.len() as isize) as usize)
        }
        Event::Note(d) => {
            let at = match current {
                Target::Note(i) => i as isize + d,
                Target::Hunk(h) if d > 0 => NOTES.partition_point(|n| n.patch < h) as isize,
                Target::Hunk(h) => NOTES.partition_point(|n| n.patch <= h) as isize - 1,
            };
            Target::Note(at.rem_euclid(NOTES.len() as isize) as usize)
        }
    };
    *state = match (&*state, next) {
        (State::Cards(_), Target::Note(i)) => State::Cards(i),
        _ => State::Review(next),
    };
    Some(next)
}
fn setup(s: &mut App) {
    let variant = *s.fixture_run.variant;
    step(
        s.kernel.slots.get_or_default(&SELECTION),
        Event::Reset(variant),
    );
}
fn reset(s: &mut App, tx: &mut Tx) {
    let variant = *s.fixture_run.variant;
    dispatch(s, tx, Event::Reset(variant));
}
fn dispatch(s: &mut App, tx: &mut Tx, event: Event) {
    if let Some(t) = step(s.kernel.slots.get_mut(&SELECTION), event) {
        tx.scroll_into_view(t.key());
    }
    tx.instant();
}
// Rune sends keys straight to the stage once a row or button has focus.
fn stage_key(s: &mut App, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    let rune::Key::Text(key) = &ev.key else {
        return false;
    };
    if ev.mods != rune::Mods::default() {
        return false;
    }
    let event = match key.as_str() {
        "c" => Event::Cards,
        "h" => Event::Hunk(-1),
        "l" => Event::Hunk(1),
        "p" => Event::Note(-1),
        "n" => Event::Note(1),
        "f" => Event::Focus,
        "r" => {
            reset(s, tx);
            return true;
        }
        _ => return false,
    };
    dispatch(s, tx, event);
    true
}
fn action(node: El, event: Event) -> El {
    node.role("button")
        .focusable(true)
        .on_press(move |s: &mut App, tx: &mut Tx| dispatch(s, tx, event))
}
fn selected_card(p: &Pal, state: &State, kind: &Kind, node: El) -> El {
    if p.forced {
        return glow(node, p.text, 0., 1.5);
    }
    // Use the same ink as the native card header, including neutral forge threads.
    let ink = match kind {
        Kind::Local => card::you_ink(p),
        Kind::P1 => p.danger,
        Kind::P2 => p.warning,
        Kind::P3 => p.info,
        Kind::GitLab | Kind::GitHub => p.text,
    };
    if matches!(state, State::Chat(_)) {
        return glow(node, ink.alpha(0.42), 0., 0.9);
    }
    let halo = glow(node, ink.alpha(0.48), 20., 1.);
    let edge = glow(halo, ink.alpha(0.68), 7., 1.);
    glow(edge, ink, 0., 1.25)
}
fn comment(p: &Pal, state: &State, id: usize) -> El {
    let note = &NOTES[id];
    let t = Target::Note(id);
    let range = if note.first == note.last {
        note.first.to_string()
    } else {
        format!("{}–{}", note.first, note.last)
    };
    let location = card::meta(p, &range);
    let key = format!("sample-{id}");
    let card = match note.kind {
        Kind::Local => card::local(p, key, location).child(card::body(p, note.body.into())),
        Kind::P1 | Kind::P2 | Kind::P3 => {
            // Priority labels are illustrative. Review stores severity on the finding.
            let (author, severity) = match note.kind {
                Kind::P1 => ("Codex · P1", "critical"),
                Kind::P2 => ("Codex · P2", "warning"),
                _ => ("Codex · P3", "info"),
            };
            card::finding(
                p,
                &key,
                author,
                Some(severity),
                None,
                note.body.into(),
                location,
            )
        }
        Kind::GitLab | Kind::GitHub => {
            let (provider, name, meta) = match note.kind {
                Kind::GitLab => ("gitlab", "maya", "GitLab · 12m ago"),
                _ => ("github", "leo", "GitHub · 5m ago"),
            };
            let thread = card::frame(
                p,
                key,
                p.text,
                card::forge::logo(p, provider),
                name,
                card::meta(p, meta),
                location,
            )
            .child(card::body(p, note.body.into()));
            if matches!(note.kind, Kind::GitLab) {
                thread
                    .child(el().w_full().h(1.).fill(p.border))
                    .child(
                        row()
                            .center_y()
                            .gap(7.)
                            .child(text(card::you()).font(card::AUTHOR).color(card::you_ink(p)))
                            .child(card::meta(p, "8m ago")),
                    )
                    .child(card::body(
                        p,
                        "Up to 30 seconds. I’ll add a timeout here.".into(),
                    ))
            } else {
                thread
            }
        }
    };
    let card = if t == state.target() {
        selected_card(p, state, &note.kind, card)
    } else {
        card
    };
    let gallery = matches!(state, State::Cards(_));
    col()
        .key(t.key())
        .w_full()
        .pl(if gallery { 0. } else { 55. })
        .pr(if gallery { 0. } else { 16. })
        .py(if gallery { 8. } else { 13. })
        .child(action(card, Event::Select(t)))
}
fn patch(p: &Pal, state: &State, i: usize) -> El {
    let h = &PATCHES[i];
    let t = Target::Hunk(i);
    let current = state.target();
    let active = matches!(state, State::Review(_));
    let accent = Style::Ice.ink(p);
    let mut body = col().w_full().fill(p.code_bg);
    let (mut old, mut new) = (h.old, h.new);
    for (index, line) in h.lines.iter().enumerate() {
        let marker = &line[..1];
        let (bg, sign) = match marker {
            "+" => (p.diff.add_row, p.diff.add_text),
            "-" => (p.diff.del_row, p.diff.del_text),
            _ => (p.code_bg, p.faint),
        };
        let ink = match current {
            Target::Hunk(_) if marker != " " && !p.forced => sign,
            _ => accent,
        };
        let strong = match current {
            Target::Hunk(n) => i == n && marker != " ",
            Target::Note(n) => {
                let note = &NOTES[n];
                note.patch == i && marker != "-" && (note.first..=note.last).contains(&new)
            }
        };
        let mut gutter = el().w(12.).center();
        if current.patch() == i {
            let opacity = match (strong, active, current) {
                (true, true, _) => 1.,
                (true, false, _) => 0.48,
                (false, true, Target::Hunk(_)) => 0.48,
                _ => 0.22,
            };
            let mut rail = el()
                .w(if strong { 3. } else { 1. })
                .h(21.)
                .fill(ink.alpha(opacity));
            if strong && active && !p.forced {
                rail = glow(rail, ink.alpha(0.7), 9., 1.);
            }
            gutter = gutter.child(rail);
        }
        let number = |n: usize, visible: bool| {
            text(if visible {
                n.to_string()
            } else {
                String::new()
            })
            .w(36.)
            .font(MONO)
            .color(if active && strong { ink } else { p.faint })
        };
        let code = row()
            .w_full()
            .key(format!("code-{i}-{index}"))
            .h(21.)
            .center_y()
            .fill(bg)
            .child(gutter)
            .child(number(old, marker != "+"))
            .child(number(new, marker != "-"))
            .child(text(marker.to_owned()).w(17.).font(MONO).color(sign))
            .child(
                text(line[1..].to_owned())
                    .font(MONO)
                    .color(p.syntax.parameter)
                    .truncate_fade(),
            );
        body = body.child(action(code, Event::Select(t)));
        if marker != "-" {
            for (id, note) in NOTES.iter().enumerate() {
                if note.patch == i && note.last == new {
                    body = body.child(comment(p, state, id));
                }
            }
            new += 1;
        }
        if marker != "+" {
            old += 1;
        }
    }
    let body = rounded_hunk(body);
    match state {
        State::Review(target) if *target == t => Style::Ice.edge(p, body, false),
        State::Chat(target) if *target == t => glow(body, accent.alpha(0.42), 0., 0.9),
        _ => body,
    }
}
fn view(s: &App, p: &Pal) -> El {
    let state = s.kernel.slots.get(&SELECTION);
    let current = state.target();
    let caption = match current {
        Target::Hunk(i) => format!("Hunk {} / {}", i + 1, PATCHES.len()),
        Target::Note(i) => format!("Comment {} / {}", i + 1, NOTES.len()),
    };
    let gallery = matches!(state, State::Cards(_));
    let focus = match state {
        State::Cards(_) => "Show diff",
        State::Review(_) => "Focus chat",
        State::Chat(_) => "Back to review",
    };
    let button = |name: &'static str, event| {
        action(
            row()
                .key(name)
                .px(9.)
                .py(6.)
                .radius(6.)
                .fill(p.layer1)
                .hover(p.hover)
                .child(text(name).font(SMALL).color(p.text)),
            event,
        )
    };
    let header = row()
        .w_full()
        .px(16.)
        .py(10.)
        .center_y()
        .gap(10.)
        .flex_wrap()
        .child(text("src/worker.rs").font(LABEL).color(p.text))
        .child(text("+7").font(MONO).color(p.diff.add_text))
        .child(text("−3").font(MONO).color(p.diff.del_text))
        .child(spacer())
        .child(text(caption).font(LABEL).color(Style::Ice.ink(p)))
        .children((!gallery).then(|| button("Cards", Event::Cards)))
        .child(button(
            focus,
            if gallery { Event::Cards } else { Event::Focus },
        ));
    let mut content = col().w_full().px(18.).py(4.);
    if gallery {
        for i in 0..NOTES.len() {
            content = content.child(comment(p, state, i));
        }
    } else {
        for (i, h) in PATCHES.iter().enumerate() {
            if i > 0 {
                content = content.child(
                    row()
                        .w_full()
                        .px(12.)
                        .py(4.)
                        .radius(4.)
                        .fill(p.layer1)
                        .child(
                            text(format!("@@ −{} +{} @@", h.old, h.new))
                                .font(MONO)
                                .color(p.muted),
                        ),
                );
            }
            content = content.child(
                col()
                    .key(Target::Hunk(i).key())
                    .w_full()
                    .py(14.)
                    .child(patch(p, state, i)),
            );
        }
    }
    let viewport = session_view::scroller::scroller("worker-review").build::<App>(
        p,
        col().w_full().grow(1.).min_h(0.),
        content,
    );
    let nav = row()
        .w_full()
        .px(14.)
        .py(10.)
        .flex_wrap()
        .gap(6.)
        .center_y()
        .children((!gallery).then(|| button("H  ↑ Hunk", Event::Hunk(-1))))
        .children((!gallery).then(|| button("L  ↓ Hunk", Event::Hunk(1))))
        .child(spacer())
        .child(button("P  ↑ Comment", Event::Note(-1)))
        .child(button("N  ↓ Comment", Event::Note(1)));
    col()
        .key("review-glow")
        .on_key(stage_key)
        .w_full()
        .h_full()
        .fill(p.bg_base)
        .child(header)
        .child(viewport)
        .child(nav)
}
