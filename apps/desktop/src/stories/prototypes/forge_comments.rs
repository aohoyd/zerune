//! Isolated branch review. All publishing, receipts and tab data live in this story.
use crate::{
    App,
    line_comments::card,
    stories::{Story, replay, stage},
};
use opencode_kernel::Slot;
use opencode_ui::{
    palette::{Pal, kit, over},
    widgets::button,
};
use rune::{Color, El, Icon, TextEdit, TextStyle, Tx, col, el, icon, row, spacer, text};
use rune_kit::ButtonVariant;
use rune_theme_opencode::icons;

rune_register::register!(crate::stories::STORY_LIST: Story = [
    Story {
        path: "Prototypes/Forge comments",
        scene: |s| { setup(s); stage(s, view); },
        knobs: &[],
        keys: &[replay(|s, _| setup(s))],
        variants: &[("GitLab 19.7", 0), ("Stage in GitLab", 1), ("Interrupted delivery", 2), ("GitHub", 3)],
    },
]);

mod cards;
use cards::{comment, feed};

static REVIEW: Slot<Review> = Slot::new();
const CODE: TextStyle = TextStyle::new(12., 450.).mono().lh(18.);
const TITLE: TextStyle = TextStyle::new(18., 570.).lh(25.);
const AUTH: &str = "src/auth.rs";
const CACHE: &str = "src/cache.rs";
const LINES: [(&str, &str, &str); 4] = [
    (AUTH, "48", "let token = store.read(user)?;"),
    (AUTH, "52", "return refresh(token).await;"),
    (CACHE, "87", "cache.insert(user, token);"),
    (CACHE, "91", "cache.prune(now);"),
];
static GITLAB: Icon = Icon {
    name: "review-gitlab",
    view: 24.,
    body: r##"<path fill="#E24329" d="M1 13 4.5 2l3.3 7h8.4l3.3-7L23 13 12 22Z"/><path fill="#FC6D26" d="M1 13l6.8-4L12 22Zm22 0-6.8-4L12 22Z"/><path fill="#FCA326" d="M1 13l5 2 6 7Zm22 0-5 2-6 7Z"/>"##,
};

// Toolbar icons inherit card::button's muted ink. Keep brand colors in the header.
static GITLAB_ACTION: Icon = Icon {
    name: "review-gitlab-action",
    view: 24.,
    body: r#"<path fill="currentColor" d="M1 13 4.5 2l3.3 7h8.4l3.3-7L23 13 12 22Z"/>"#,
};

#[derive(Default, PartialEq)]
enum Host {
    #[default]
    Current,
    Legacy,
    Interrupted,
    GitHub,
}

impl Host {
    fn action_icon(&self) -> &'static Icon {
        match self {
            Self::GitHub => &icons::GITHUB,
            _ => &GITLAB_ACTION,
        }
    }

    fn logo(&self, p: &Pal) -> El {
        match self {
            Self::GitHub => icon(&icons::GITHUB, 16.).color(p.text),
            _ => icon(&GITLAB, 16.),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            _ => "GitLab",
        }
    }

    fn request(&self) -> &'static str {
        match self {
            Self::GitHub => "PR #142",
            _ => "MR !142",
        }
    }

    fn number(&self) -> &'static str {
        match self {
            Self::GitHub => "#142",
            _ => "!142",
        }
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Delivery {
    Local,
    Staged,
    Posted,
}
enum Note {
    Resolved,
    Empty,
    Saved(String, Delivery),
}
#[derive(Default)]
enum State {
    #[default]
    Review,
    OtherTab,
    Edit(usize, Box<TextEdit>),
    Confirm(usize),
    Menu(Item),
    Discuss(Item),
    Reply(Item, Box<TextEdit>),
    Select(u8),
    Check(u8),
    Staged(u8),
    Posted(u8),
}
#[derive(Default)]
enum Thread {
    #[default]
    Collapsed,
    Expanded,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
    Note(usize),
    Maya,
    Leo,
    Finding,
}

struct Review {
    host: Host,
    state: State,
    notes: [Note; 4],
    thread: Thread,
    replies: Vec<(Item, String)>,
    finding: Finding,
}
#[derive(Default)]
enum Finding {
    #[default]
    Open,
    Resolved,
}
impl Default for Review {
    fn default() -> Self {
        Self {
            state: State::Review,
            host: Host::Current,
            thread: Thread::Collapsed,
            replies: Vec::new(),
            finding: Finding::Open,
            notes: [
                Note::Saved(
                    "Can we check the expiry before returning a cached token?".into(),
                    Delivery::Local,
                ),
                Note::Saved(
                    "Please share the refresh between concurrent requests.".into(),
                    Delivery::Local,
                ),
                Note::Saved(
                    "Use the workspace ID in this key too.".into(),
                    Delivery::Local,
                ),
                Note::Empty,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Event {
    Reset(usize),
    Back,
    Switch,
    Expand,
    Edit(usize),
    Save,
    Post(usize),
    Menu(Item),
    Discuss(Item),
    Resolve(Item),
    Reply(Item),
    Batch,
    Toggle(u8),
    Submit,
    Check,
    Finish,
}
impl Review {
    fn eligible(&self) -> u8 {
        self.notes
            .iter()
            .enumerate()
            .fold(0, |mask, (i, n)| match n {
                Note::Saved(_, Delivery::Local) => mask | (1 << i),
                _ => mask,
            })
    }
    fn body(&self, i: usize) -> &str {
        match &self.notes[i] {
            Note::Saved(body, _) => body,
            Note::Empty | Note::Resolved => "",
        }
    }
    fn deliver(&mut self, mask: u8, status: Delivery) -> State {
        for (i, n) in self.notes.iter_mut().enumerate() {
            if mask & (1 << i) != 0
                && let Note::Saved(_, d) = n
            {
                *d = status;
            }
        }
        match status {
            Delivery::Posted => State::Posted(mask),
            Delivery::Staged => State::Staged(mask),
            Delivery::Local => State::Review,
        }
    }
}

fn step(r: &mut Review, event: Event) {
    use State::*;
    let all = r.eligible();
    let on_feed = matches!(r.state, Review | Confirm(_) | Menu(_) | Discuss(_));
    r.state = match (&r.state, event) {
        (_, Event::Reset(variant)) => {
            *r = self::Review {
                host: match variant {
                    1 => Host::Legacy,
                    2 => Host::Interrupted,
                    3 => Host::GitHub,
                    _ => Host::Current,
                },
                ..self::Review::default()
            };
            Review
        }
        (_, Event::Switch) if on_feed => OtherTab,
        (OtherTab, Event::Switch) => Review,
        (_, Event::Expand) if on_feed => {
            r.thread = match r.thread {
                Thread::Collapsed => Thread::Expanded,
                Thread::Expanded => Thread::Collapsed,
            };
            Review
        }
        (_, Event::Edit(i))
            if on_feed && (all & (1 << i) != 0 || matches!(r.notes[i], Note::Empty)) =>
        {
            Edit(i, Box::new(TextEdit::new(r.body(i))))
        }
        (Edit(i, field), Event::Save) if !field.text.trim().is_empty() => {
            r.notes[*i] = Note::Saved(field.text.trim().to_owned(), Delivery::Local);
            Review
        }
        (Menu(active), Event::Menu(item)) if *active == item => Review,
        (_, Event::Menu(item)) if on_feed => Menu(item),
        (_, Event::Discuss(item)) if on_feed => Discuss(item),
        (_, Event::Resolve(Item::Finding)) if on_feed => {
            r.finding = Finding::Resolved;
            Review
        }
        (_, Event::Resolve(Item::Note(i))) if on_feed && all & (1 << i) != 0 => {
            r.notes[i] = Note::Resolved;
            Review
        }
        (_, Event::Reply(item)) if on_feed && r.replies.len() < 16 => {
            Reply(item, Box::new(TextEdit::new("")))
        }
        (Reply(item, field), Event::Submit) if !field.text.trim().is_empty() => {
            r.replies.push((*item, field.text.trim().to_owned()));
            Review
        }
        (Confirm(active), Event::Post(i)) if *active == i && all & (1 << i) != 0 => {
            r.notes[i] = Note::Saved(r.body(i).into(), Delivery::Posted);
            Review
        }
        (_, Event::Post(i)) if on_feed && all & (1 << i) != 0 => Confirm(i),
        (_, Event::Batch) if on_feed && all != 0 => Select(0),
        (Select(mask), Event::Toggle(bits)) => Select(if bits == all && *mask != all {
            all
        } else {
            mask ^ (bits & all)
        }),
        (Select(mask), Event::Submit) if *mask != 0 => match r.host {
            Host::Legacy => r.deliver(*mask, Delivery::Staged),
            Host::Interrupted => Check(*mask),
            Host::Current | Host::GitHub => r.deliver(*mask, Delivery::Posted),
        },
        (Check(mask), Event::Check) | (Staged(mask), Event::Finish) => {
            r.deliver(*mask, Delivery::Posted)
        }
        (
            Edit(..) | Reply(..) | Confirm(_) | Discuss(_) | Menu(_) | Select(_) | Posted(_),
            Event::Back,
        ) => Review,
        _ => return,
    };
}
fn setup(s: &mut App) {
    let v = *s.fixture_run.variant;
    step(s.kernel.slots.get_or_default(&REVIEW), Event::Reset(v));
}
fn dispatch(s: &mut App, tx: &mut Tx, event: Event) {
    step(s.kernel.slots.get_mut(&REVIEW), event);
    tx.instant();
}
fn blue(p: &Pal) -> Color {
    if p.forced {
        return p.text;
    }
    opencode_plugin_runtime::theme::srgb_rgba8(if p.dark {
        [116, 178, 255, 255]
    } else {
        [24, 92, 190, 255]
    })
}
fn action(p: &Pal, label: &'static str, event: Event, primary: bool) -> El {
    button(
        label,
        if primary {
            ButtonVariant::Contrast
        } else {
            ButtonVariant::Ghost
        },
    )
    .on_press(move |s: &mut App, tx: &mut Tx| dispatch(s, tx, event))
    .build(&kit(p))
    .key(format!("forge-{event:?}"))
}
fn line() -> El {
    row().w_full().center_y().gap(8.)
}
fn rule(p: &Pal) -> El {
    el().w_full().h(1.).fill(p.border_muted)
}
fn title(p: &Pal, t: &str) -> El {
    text(t.to_owned()).font(TITLE).color(p.text).w_full().wrap()
}
fn label(p: &Pal, t: &str) -> El {
    text(t.to_owned())
        .font(card::AUTHOR)
        .color(p.text)
        .shrink()
        .min_w(0.)
        .truncate_fade()
}
fn stack() -> El {
    col().w_full().gap(10.)
}
fn location(i: usize) -> String {
    format!("{} · line {}", LINES[i].0, LINES[i].1)
}
fn code(p: &Pal, i: usize) -> El {
    let (_, n, source) = LINES[i];
    line()
        .px(9.)
        .py(3.)
        .radius(4.)
        .fill(over(p.bg_base, p.success, 0.08))
        .child(text(n).font(CODE).color(p.muted))
        .child(text("+").font(CODE).color(p.success))
        .child(
            text(source)
                .font(CODE)
                .color(p.text)
                .shrink()
                .min_w(0.)
                .wrap_anywhere(),
        )
}
fn choice(p: &Pal, name: &str, detail: Option<&str>, bits: u8, mask: u8) -> El {
    let checked = mask & bits == bits;
    let ink = if checked { blue(p) } else { p.muted };
    let mark = el()
        .size(17., 17.)
        .center()
        .radius(4.)
        .border(1., ink)
        .child(
            text(if checked {
                "✓"
            } else if mask & bits != 0 {
                "−"
            } else {
                ""
            })
            .font(card::AUTHOR)
            .color(ink),
        );
    let body = col()
        .grow(1.)
        .min_w(0.)
        .gap(3.)
        .child(label(p, name))
        .children(detail.map(|t| card::body(p, t.into())));
    line()
        .key(format!("pick-{bits}-{name}"))
        .role("checkbox")
        .focusable(true)
        .checked(checked)
        .label(name.to_owned())
        .padding(10.)
        .radius(7.)
        .border(1., if checked { ink } else { p.border })
        .fill(if checked {
            over(p.layer1, ink, 0.07)
        } else {
            p.layer1
        })
        .hover(p.hover)
        .child(mark)
        .child(body)
        .on_press(move |s: &mut App, tx: &mut Tx| dispatch(s, tx, Event::Toggle(bits)))
}
fn checklist(p: &Pal, r: &Review, mask: u8) -> El {
    let all = r.eligible();
    let mut list = stack().child(choice(p, "Select all", None, all, mask));
    for path in [AUTH, CACHE] {
        let eligible = LINES
            .iter()
            .enumerate()
            .filter(|(i, l)| l.0 == path && all & (1 << i) != 0);
        if eligible.clone().next().is_none() {
            continue;
        }
        list = list.child(label(p, path));
        for (i, (_, n, _)) in eligible {
            list = list.child(choice(
                p,
                &format!("Line {n}"),
                Some(r.body(i)),
                1 << i,
                mask,
            ));
        }
    }
    list
}
fn destination(p: &Pal, r: &Review) -> El {
    line().child(r.host.logo(p)).child(card::meta(
        p,
        &format!(
            "{}   /   orbit / desktop   /   {}    ·    @alex",
            r.host.name(),
            r.host.number()
        ),
    ))
}
fn selected(p: &Pal, r: &Review, mask: u8) -> El {
    let mut list = stack();
    for i in 0..LINES.len() {
        if mask & (1 << i) != 0 {
            list = list.child(label(p, &location(i))).child(comment(p, r, i));
        }
    }
    list
}

fn view(s: &App, p: &Pal) -> El {
    let r = s.kernel.slots.get(&REVIEW);
    let mut header = stack().max_w(760.).px(16.).py(12.);
    let mut footer = line().max_w(760.).px(16.).py(10.);
    let mut content = stack().padding(16.).max_w(760.);
    let count = r.eligible().count_ones();
    let cancel = || action(p, "Cancel", Event::Back, false);
    let version = match r.host {
        Host::Current => "GitLab 19.7",
        Host::GitHub => "GitHub",
        Host::Legacy => "GitLab 18.9",
        Host::Interrupted => "GitLab 19.7 · Offline after send",
    };
    let scroll = match &r.state {
        State::Review
        | State::OtherTab
        | State::Confirm(_)
        | State::Menu(_)
        | State::Discuss(_) => {
            let other = matches!(r.state, State::OtherTab);
            let mut tabs = line();
            let names = match r.host {
                Host::GitHub => ["#142   Token refresh", "#136   Sidebar"],
                _ => ["!142   Token refresh", "!136   Sidebar"],
            };
            for (active, name) in [(!other, names[0]), (other, names[1])] {
                tabs = tabs.child(if active {
                    row()
                        .px(10.)
                        .h(30.)
                        .center_y()
                        .radius(6.)
                        .fill(p.pressed)
                        .child(label(p, name))
                } else {
                    action(p, name, Event::Switch, false)
                });
            }
            header = header.child(tabs);
            if other {
                header = header.child(title(p, "Remember the sidebar width"));
                content = content.child(label(p, "src/sidebar.rs")).child(
                    card::frame(
                        p,
                        "other".into(),
                        p.text,
                        r.host.logo(p),
                        "leo",
                        card::meta(p, &format!("{}  ·  5m ago", r.host.name())),
                        card::tools(),
                    )
                    .child(card::body(p, "Can we store this per window?".into())),
                );
                footer = footer.child(card::meta(
                    p,
                    &format!("Switch back to {} to resume the review.", r.host.number()),
                ));
                "forge-sidebar"
            } else {
                let mut bar = line()
                    .child(r.host.logo(p))
                    .child(label(p, &format!("Review   ·   {}", r.host.number())))
                    .child(spacer());
                if count > 0 {
                    bar = bar.child(action(p, "Review & send", Event::Batch, true));
                }
                header = header
                    .child(bar)
                    .child(title(p, "Refresh expired tokens before reconnecting"))
                    .child(
                        line()
                            .child(text("Open").font(card::META).color(p.success))
                            .child(card::meta(
                                p,
                                &format!("fix/token-refresh → dev    ·    {count} local"),
                            )),
                    );
                content = content.child(feed(p, r));
                if let State::Discuss(item) = &r.state {
                    footer = footer
                        .child(icon(&opencode_ui::ask_ai::STARS, 16.).color(blue(p)))
                        .child(
                            card::meta(p, "Chat draft · Attached").help(cards::excerpt(r, *item)),
                        )
                        .child(label(p, &cards::excerpt(r, *item)))
                        .child(spacer())
                        .child(cards::tool(p, "Dismiss", &icons::XMARK_SMALL, Event::Back));
                } else {
                    footer = footer
                        .child(card::meta(p, version))
                        .child(spacer())
                        .child(card::meta(p, "Simulation  ·  R to reset"));
                }
                "forge-auth"
            }
        }
        State::Edit(_, edit) | State::Reply(_, edit) => {
            let (heading, context, caption, submit, event) = match &r.state {
                State::Edit(i, _) => (
                    if r.body(*i).is_empty() {
                        "Add comment"
                    } else {
                        "Edit comment"
                    },
                    stack().child(label(p, &location(*i))).child(code(p, *i)),
                    "Private until posted",
                    "Save",
                    Event::Save,
                ),
                State::Reply(item, _) => (
                    if r.host == Host::GitHub {
                        "Reply on PR #142"
                    } else {
                        "Reply on MR !142"
                    },
                    stack()
                        .child(destination(p, r))
                        .child(card::body(p, cards::excerpt(r, *item))),
                    if r.host == Host::GitHub {
                        "GitHub · @alex"
                    } else {
                        "GitLab · @alex"
                    },
                    "Post reply",
                    Event::Submit,
                ),
                _ => unreachable!(),
            };
            header = header.child(title(p, heading));
            content = content.child(context).child(
                rune_kit::TextArea::new(edit)
                    .label("Comment")
                    .width(None)
                    .auto_grow(3, 8)
                    .return_inserts_newline(true)
                    .selection_style(p.field_selection)
                    .on_edit_opt(
                        |s: &mut App| match &mut s.kernel.slots.get_mut(&REVIEW).state {
                            State::Edit(_, field) | State::Reply(_, field) => Some(field.as_mut()),
                            _ => None,
                        },
                    )
                    .build(&kit(p))
                    .key("forge-editor"),
            );
            footer = footer
                .child(card::meta(p, caption))
                .child(spacer())
                .child(cancel())
                .child(action(p, submit, event, true).disabled(edit.text.trim().is_empty()));
            "forge-edit"
        }
        State::Select(mask) => {
            let legacy = r.host == Host::Legacy;
            header = header
                .child(title(p, "Review & send"))
                .child(destination(p, r));
            content = content.child(card::body(p,if legacy {
                "This server can only publish all drafts. Stage your selection privately, then check for other pending drafts in GitLab before submitting.".into()
            } else {"Submit one review. Unchecked comments stay private in this session.".into()}))
                .child(checklist(p,r,*mask));
            footer = footer
                .child(card::meta(
                    p,
                    &format!("{} of {count} selected", mask.count_ones()),
                ))
                .child(spacer())
                .child(cancel())
                .child(
                    action(
                        p,
                        if legacy {
                            "Stage in GitLab"
                        } else {
                            "Submit review"
                        },
                        Event::Submit,
                        true,
                    )
                    .disabled(*mask == 0),
                );
            "forge-pick"
        }
        State::Check(mask) => {
            header = header
                .child(title(p, "Delivery unconfirmed"))
                .child(destination(p, r));
            content = content.child(card::body(p,format!("The connection dropped after submitting {} comments. Check GitLab before trying again. This check won’t resend anything.",mask.count_ones())));
            footer = footer
                .child(spacer())
                .child(action(p, "Check delivery", Event::Check, true));
            "forge-check"
        }
        State::Staged(mask) => {
            header = header
                .child(title(p, "Private drafts staged"))
                .child(destination(p, r));
            content = content.child(card::body(p,"In GitLab, check for other drafts before you submit the review. The button below simulates completing that step.".into()))
                .child(selected(p,r,*mask));
            footer = footer.child(spacer()).child(action(
                p,
                "Simulate submission in GitLab",
                Event::Finish,
                true,
            ));
            "forge-staged"
        }
        State::Posted(mask) => {
            header = header
                .child(title(
                    p,
                    if mask.count_ones() > 1 {
                        "Review submitted"
                    } else {
                        "Comment posted"
                    },
                ))
                .child(destination(p, r));
            content = content
                .child(
                    text(format!("{} posted  ·  {count} local", mask.count_ones()))
                        .font(card::AUTHOR)
                        .color(p.success),
                )
                .child(selected(p, r, *mask));
            footer = footer
                .child(spacer())
                .child(action(p, "Back to review", Event::Back, true));
            "forge-posted"
        }
    };
    let viewport = session_view::scroller::scroller(scroll).build::<App>(
        p,
        col().w_full().grow(1.).min_h(0.),
        col().w_full().center().child(content),
    );
    col()
        .w_full()
        .h_full()
        .radius(10.)
        .fill(p.bg_base)
        .box_shadow(Pal::ring_out(p.ring))
        .clip_rounded(10.)
        .child(col().w_full().center().child(header.key(scroll)))
        .child(rule(p))
        .child(viewport)
        .child(rule(p))
        .child(col().w_full().center().child(footer.key(scroll)))
}
