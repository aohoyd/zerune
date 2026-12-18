//! A single request in the playground's isolated session. No forge or agent calls.
use opencode_kernel::Slot;
use opencode_ui::{
    palette::kit,
    widgets::{BODY, button},
};
use rune::{El, TextStyle, Tx, col, el, row, spacer, text};
use rune_kit::ButtonVariant;
use serde_json::{Value, json};

use crate::stories::{Story, replay, stage};
use crate::view::{UI, UI_MED};
use crate::{App, palette::Pal, panels, review};

#[derive(Clone, Copy, Default, PartialEq)]
enum State {
    #[default]
    Changes,
    Overview,
    Discussions,
    Review,
    Agent,
}

enum Event {
    Select(State),
}

fn step(state: &mut State, event: Event) {
    match event {
        Event::Select(next) => *state = next,
    }
}

static PAGE: Slot<State> = Slot::new();
static SIZE: Slot<(f32, f32)> = Slot::new();

rune_register::register!(crate::stories::STORY_LIST: Story = [
    Story {
        path: "Prototypes/Pull requests",
        scene: |s| {
            setup(s);
            stage(s, page);
        },
        knobs: &[],
        keys: &[replay(|s, _| setup(s))],
        variants: &[
            ("Changes", 0),
            ("Overview", 1),
            ("Discussions", 2),
            ("Review draft", 3),
            ("Review with agent", 4),
        ],
    },
]);

fn setup(s: &mut App) {
    // Follow packages/desktop/apps/desktop/src/surfaces/review/stories.rs, with the
    // PR patch installed before the Review plugin first asks for the session diff.
    crate::open_scene(s);
    s.finish_stream();
    let page = match *s.fixture_run.variant {
        1 => State::Overview,
        2 => State::Discussions,
        3 => State::Review,
        4 => State::Agent,
        _ => State::Changes,
    };
    step(s.kernel.slots.get_or_default(&PAGE), Event::Select(page));
    s.kernel.slots.get_or_default(&SIZE);
    let fixture = &mut s.fixture_run.fixture;
    fixture["diffs"] = serde_json::from_str(include_str!("changes.json")).expect("PR changes");
    fixture["vcs"]["branch"] = json!({"current": "fix/tab-scroll", "default": "dev"});
    fixture["file_contents"] = Value::Null;
    *s.kernel.slots.get_mut(&panels::SIDE) = Default::default();
    *s.kernel.slots.get_mut(&review::REVIEW) = Default::default();
    let Some(sid) = s.active_session_id().map(str::to_owned) else {
        return;
    };
    crate::plugin_host::boot_builtin(s, "review");
    s.show_side_tab(&sid, "review:changes", None);
    s.ensure_session_review(&sid);
}

fn changes(s: &App, p: &Pal) -> El {
    let size = *s.kernel.slots.get(&SIZE);
    let area =
        col()
            .key("pr-changes")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .on_layout_tx(|s: &mut App, [_, _, w, h], tx: &mut Tx| {
                if *s.kernel.slots.untracked(&SIZE) != (w, h) {
                    *s.kernel.slots.get_mut(&SIZE) = (w, h);
                    tx.instant();
                } else {
                    tx.live_only();
                }
            });
    let region = s.resolve_side_region();
    let Some((region, entry)) = region.as_ref().and_then(|r| r.entry("review:changes").map(|e| (r, e))) else {
        return area
            .center()
            .child(text("Review panel unavailable").font(UI).color(p.muted));
    };
    // Embed just the panel content, without the side pane's second tab strip.
    area.child(entry.provider.render(
        s,
        p,
        &panels::PanelViewCtx {
            plugin: entry.provider.plugin,
            session_id: &region.view_session,
            directory: &region.directory,
            project_id: &region.project_id,
            pane: panels::SessionPane::Side,
            pane_size: size,
            env_scale: opencode_ui::scroller::device_scale(),
            tab: &entry.tab,
            visible: true,
            focused: s.kernel.slots.get(&panels::SIDE).focus.is_focused(),
            mobile: false,
        },
    ))
}

fn page(s: &App, p: &Pal) -> El {
    let current = *s.kernel.slots.get(&PAGE);
    let action = |name: &'static str, target, variant| {
        button(name, variant)
            .on_press(move |s: &mut App, tx: &mut Tx| {
                step(s.kernel.slots.get_mut(&PAGE), Event::Select(target));
                tx.instant();
            })
            .build(&kit(p))
            .key(name)
    };
    let tab = |name, target| {
        let b = action(name, target, ButtonVariant::Ghost);
        if current == target { b.fill(p.pressed) } else { b }
    };
    let header = col()
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    text("#142   /   aohoyd / zerune")
                        .font(UI)
                        .color(p.muted)
                        .truncate_fade(),
                )
                .child(spacer())
                .child(action("Review with agent", State::Agent, ButtonVariant::Ghost))
                .child(action("Review", State::Review, ButtonVariant::Contrast)),
        )
        .child(
            text("Restore scroll position when switching tabs")
                .font(TextStyle::new(19.0, 550.0).lh(26.0))
                .color(p.text)
                .w_full()
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(text("Open").font(UI_MED).color(p.success))
                .child(
                    text("Maya  ·  12m ago  ·  fix/tab-scroll → dev")
                        .font(UI)
                        .color(p.muted)
                        .truncate_fade(),
                )
                .child(spacer())
                .child(text("+23").font(UI_MED).color(p.success))
                .child(text("−4").font(UI_MED).color(p.danger)),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(4.0)
                .child(tab("Overview", State::Overview))
                .child(tab("Changes  6", State::Changes))
                .child(tab("Discussions  4", State::Discussions))
                .child(spacer())
                .child(text("Checks passed").font(UI).color(p.success).truncate_fade()),
        );
    let body = match current {
        State::Changes => changes(s, p),
        _ => details(p, current),
    };
    col()
        .key("pr-page")
        .w_full()
        .h_full()
        .radius(10.0)
        .fill(p.bg_base)
        .box_shadow(Pal::ring_out(p.ring))
        .clip_rounded(10.0)
        .child(header)
        .child(el().w_full().h(1.0).fill(p.border_muted))
        .child(body)
}

fn details(p: &Pal, page: State) -> El {
    let title = |label| text(label).font(UI_MED).color(p.text);
    let card = |author, location, message| {
        col()
            .w_full()
            .padding(16.0)
            .gap(8.0)
            .radius(8.0)
            .fill(p.layer1)
            .child(
                row()
                    .w_full()
                    .center_y()
                    .gap(10.0)
                    .child(title(author))
                    .child(text(location).font(UI).color(p.muted).truncate_fade()),
            )
            .child(text(message).font(BODY).color(p.text).wrap().w_full())
    };
    let stack = col().w_full().max_w(720.0).padding(20.0).gap(12.0);
    let content = match page {
        State::Overview => {
            let mut list = stack.child(card("Maya", "opened this pull request  ·  12m ago",
                "Switching away from a long conversation used to jump back to the latest message. This keeps the first visible message and its offset for each tab. A conversation pinned to the bottom still follows new messages."))
                .child(title("Checks"));
            for check in ["Desktop build", "Guardrails", "Web build"] {
                list = list.child(row().w_full().center_y().child(text(check).font(UI).color(p.text))
                    .child(spacer()).child(text("Passed").font(UI).color(p.success)));
            }
            list.child(title("Awaiting review"))
        }
        State::Discussions => stack.child(title("3 unresolved"))
            .child(card("Leo", "src/session/scroll.rs:45  ·  18m ago",
                "What happens if the anchor message was deleted while this tab was in the background?"))
            .child(card("Maya", "src/session/timeline.rs:92  ·  31m ago",
                "Restoring after mount keeps the first frame in the right place."))
            .child(card("Leo", "Resolved  ·  src/shell/tabs.rs:114  ·  42m ago",
                "Good catch. This keeps the map bounded by the number of open tabs."))
            .child(card("Maya", "General  ·  1h ago",
                "I also checked switching tabs while the agent is streaming. The active conversation keeps following the last message.")),
        State::Review => stack.child(title("Review #142"))
            .child(card("You", "Private draft  ·  src/session/scroll.rs:45",
                "Could we fall back to the nearest visible message when the anchor disappears?"))
            .child(card("Summary", "Request changes",
                "The per-tab position looks good. Please handle deleted anchors before merging.")),
        State::Agent => stack.child(title("Review with agent"))
            .child(card("Context", "PR #142  ·  6 files", "fix/tab-scroll → dev"))
            .child(card("Prompt", "New chat  ·  Draft",
                "Review how this change restores the reading position. What happens when a message is deleted or a tab closes during streaming?")),
        State::Changes => unreachable!(),
    };
    session_view::scroller::scroller("pr-details").build::<App>(
        p,
        col().w_full().grow(1.0).min_h(0.0),
        col().w_full().center().child(content),
    )
}
