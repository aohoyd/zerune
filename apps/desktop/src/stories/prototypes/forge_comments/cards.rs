//! Mirror line_comments/projection.rs and custom_diff/annotations/discussion.rs.
//! Bind controls only to this story, never to the live chat or forge.
use super::*;

static CHECK: Icon = Icon {
    name: "forge-preview-confirm",
    view: 16.,
    body: r#"<path d="m2.5 8 3.5 3.5L13.5 4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" stroke-linecap="round"/>"#,
};

pub(super) fn excerpt(r: &Review, item: Item) -> String {
    match item {
        Item::Note(i) => r.body(i),
        Item::Maya => "Should we keep the old token if the refresh times out?",
        Item::Leo => "The old cache used a fixed limit of 100 entries.",
        Item::Finding => "This request can hang indefinitely if the server never responds.",
    }
    .into()
}

pub(super) fn tool(p: &Pal, title: &str, glyph: &'static Icon, event: Event) -> El {
    card::button(p, format!("tool-{event:?}"), title, glyph)
        .on_press(move |s: &mut App, tx: &mut Tx| dispatch(s, tx, event))
}
fn local(r: &Review, item: Item) -> Option<usize> {
    match item {
        Item::Note(i) if r.eligible() & (1 << i) != 0 => Some(i),
        _ => None,
    }
}
fn tools(p: &Pal, r: &Review, item: Item) -> El {
    let mut bar = card::tools();
    if let Some(i) = local(r, item) {
        if matches!(r.state,State::Confirm(n) if n==i) {
            let ink = blue(p);
            let confirm = el()
                .key(format!("confirm-{i}"))
                .size(24., 24.)
                .center()
                .radius(5.)
                .role("button")
                .focusable(true)
                .label(format!("Confirm post to {}", r.host.request()))
                .help(format!("Post to {} as @alex", r.host.request()))
                .fill(over(p.layer1, ink, 0.2))
                .hover(over(p.layer1, ink, 0.32))
                .child(icon(&CHECK, 16.).color(ink))
                .on_press(move |s: &mut App, tx: &mut Tx| dispatch(s, tx, Event::Post(i)));
            bar = bar
                .child(tool(p, "Cancel posting", &icons::XMARK_SMALL, Event::Back))
                .child(confirm);
        } else {
            bar = bar
                .child(tool(
                    p,
                    "Resolve",
                    &icons::XMARK_SMALL,
                    Event::Resolve(item),
                ))
                .child(tool(
                    p,
                    &format!("Post to {}", r.host.request()),
                    r.host.action_icon(),
                    Event::Post(i),
                ));
        }
    } else if item == Item::Finding {
        bar = bar.child(tool(
            p,
            "Resolve",
            &icons::XMARK_SMALL,
            Event::Resolve(item),
        ));
    } else if r.replies.len() < 16 {
        bar = bar.child(tool(p, "Reply", &card::REPLY, Event::Reply(item)));
    }
    bar.child(tool(
        p,
        "Discuss",
        &opencode_ui::ask_ai::STARS,
        Event::Discuss(item),
    ))
    .child(tool(
        p,
        "Comment actions",
        &icons::OUTLINE_DOTS,
        Event::Menu(item),
    ))
}
fn extra(p: &Pal, r: &Review, item: Item, mut c: El) -> El {
    if matches!(r.state,State::Menu(open) if open==item) {
        let mut menu = row()
            .key("actions")
            .center_y()
            .gap(3.)
            .radius(6.)
            .fill(p.layer1);
        if let Some(i) = local(r, item) {
            menu = menu
                .child(action(p, "Edit", Event::Edit(i), false))
                .child(action(
                    p,
                    if r.host == Host::GitHub {
                        "Post to PR"
                    } else {
                        "Post to MR"
                    },
                    Event::Post(i),
                    false,
                ));
        } else if item == Item::Finding {
            menu = menu.child(action(p, "Resolve", Event::Resolve(item), false));
        } else if r.replies.len() < 16 {
            menu = menu.child(action(p, "Reply", Event::Reply(item), false));
        }
        c = c.child(
            line()
                .key("options")
                .child(spacer())
                .child(menu.child(action(p, "Discuss", Event::Discuss(item), false))),
        );
    }
    for (n, (target, body)) in r.replies.iter().enumerate() {
        if *target == item {
            c = c.child(
                col()
                    .w_full()
                    .key(format!("reply-{n}"))
                    .gap(4.)
                    .child(rule(p))
                    .child(
                        line()
                            .child(text("You").font(card::AUTHOR).color(blue(p)).help("@alex"))
                            .child(card::meta(p, &format!("{}  ·  Just now", r.host.name()))),
                    )
                    .child(card::body(p, body.clone())),
            );
        }
    }
    c
}

fn thread(p: &Pal, r: &Review) -> El {
    let expanded = matches!(r.thread, Thread::Expanded);
    let disclosure = row()
        .key("replies")
        .role("button")
        .focusable(true)
        .label("1 reply")
        .expanded(expanded)
        .center_y()
        .h(22.)
        .radius(4.)
        .gap(4.)
        .hover(p.hover)
        .child(
            icon(
                if expanded {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON_RIGHT
                },
                14.,
            )
            .color(p.icon_muted),
        )
        .child(card::meta(p, "1 reply"))
        .on_press(|s: &mut App, tx: &mut Tx| dispatch(s, tx, Event::Expand));
    let mut c = card::frame(
        p,
        "maya".into(),
        p.text,
        r.host.logo(p),
        "maya",
        card::meta(p, &format!("{}  ·  12m ago", r.host.name())),
        tools(p, r, Item::Maya),
    )
    .child(card::body(p, excerpt(r, Item::Maya)))
    .child(disclosure);
    if expanded {
        c=c.child(col().key("original-reply").w_full().gap(4.).child(rule(p))
            .child(line().child(text("You").font(card::AUTHOR).color(blue(p)).help("@alex"))
                .child(card::meta(p,&format!("{}  ·  8m ago", r.host.name()))))
            .child(card::body(p,"Only while it’s still valid. Otherwise we should ask the user to sign in again.".into())));
    }
    extra(p, r, Item::Maya, c)
}
pub(super) fn comment(p: &Pal, r: &Review, i: usize) -> El {
    let Note::Saved(body, status) = &r.notes[i] else {
        return row().key(format!("add-{i}")).child(tool(
            p,
            "Add comment",
            &icons::PLUS,
            Event::Edit(i),
        ));
    };
    let item = Item::Note(i);
    let active = matches!(
        r.state,
        State::Review | State::Menu(_) | State::Discuss(_) | State::Confirm(_)
    );
    let actions = if active {
        tools(p, r, item)
    } else {
        card::tools()
    };
    let key = format!("note-{i}");
    let mut c = if *status == Delivery::Local {
        let mut palette = *p;
        palette.info = blue(p);
        if matches!(r.state,State::Confirm(n) if n==i) {
            card::frame(
                p,
                key,
                blue(p),
                r.host.logo(p),
                "You",
                text(format!("Post to {}?", r.host.number()))
                    .font(card::META)
                    .color(blue(p))
                    .help("orbit / desktop · @alex"),
                actions,
            )
        } else {
            card::local(&palette, key, actions)
        }
    } else {
        let meta = if *status == Delivery::Posted {
            "Posted"
        } else {
            "Staged"
        };
        card::frame(
            p,
            key,
            blue(p),
            r.host.logo(p),
            "You",
            card::meta(p, &format!("{}  ·  {meta}", r.host.name())).help("@alex"),
            actions,
        )
    };
    let mut message = card::body(p, body.clone());
    if *status == Delivery::Local {
        message = message
            .key("edit")
            .role("button")
            .focusable(true)
            .label("Edit comment")
            .help("Edit comment")
            .on_press(move |s: &mut App, tx: &mut Tx| dispatch(s, tx, Event::Edit(i)));
    }
    c = c.child(message);
    extra(p, r, item, c)
}
pub(super) fn feed(p: &Pal, r: &Review) -> El {
    let mut content = stack();
    for (i, (path, _, _)) in LINES.iter().enumerate() {
        if i == 0 || LINES[i - 1].0 != *path {
            content = content.child(
                line().pt(4.).child(label(p, path)).child(spacer()).child(
                    text(if i == 0 { "+12   −3" } else { "+4   −1" })
                        .font(CODE)
                        .color(p.muted),
                ),
            );
        }
        content = content.child(code(p, i)).child(comment(p, r, i));
        if i == 0 {
            content = content.child(thread(p, r));
        }
        if i == 1 && matches!(r.finding, Finding::Open) {
            content = content.child(extra(
                p,
                r,
                Item::Finding,
                card::finding(
                    p,
                    "timeout",
                    "Reviewer",
                    Some("warning"),
                    None,
                    excerpt(r, Item::Finding),
                    tools(p, r, Item::Finding),
                ),
            ));
        }
    }
    content.child(extra(
        p,
        r,
        Item::Leo,
        card::frame(
            p,
            "old".into(),
            p.text,
            r.host.logo(p),
            "leo",
            card::badge(
                p,
                p.warning,
                "Outdated",
                icon(&icons::WARNING, 13.).color(p.warning),
            ),
            tools(p, r, Item::Leo),
        )
        .child(card::body(p, excerpt(r, Item::Leo))),
    ))
}
