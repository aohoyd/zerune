//! Native cards share the diff's row measurement and scrolling. The review plugin
//! owns thread disclosure, permissions and all actions.
use super::{Annotation, Data, El, Pal, Press, UI_SMALL, col, text};
use crate::line_comments::card::{self, AUTHOR, META};
use rune::{icon, row};
use rune_theme_opencode::icons;

#[derive(serde::Deserialize, Hash)]
pub(super) struct Card {
    forge: String,
    time: Option<String>,
    actions: String,
    attach: Option<bool>,
    reply: Option<String>,
    toggle: Option<String>,
    expanded: Option<bool>,
    replies: Option<Vec<Reply>>,
    outdated: Option<String>,
    original: Option<String>,
}

#[derive(serde::Deserialize, Hash)]
struct Reply {
    author: String,
    #[serde(default)]
    mine: bool,
    time: Option<String>,
    body: String,
}

fn arrow(p: &Pal, expanded: bool) -> El {
    icon(
        if expanded {
            &icons::CHEVRON_DOWN
        } else {
            &icons::CHEVRON_RIGHT
        },
        14.,
    )
    .color(p.icon_muted)
}

pub(super) fn header(p: &Pal, title: &str, count: usize, collapsed: bool) -> El {
    row()
        .key("file-header")
        .w_full()
        .px(12.)
        .py(7.)
        .center_y()
        .gap(6.)
        .fill(p.bg_base)
        .border_sides([0., 0., 1., 0.], p.border)
        .border_layout()
        .child(arrow(p, !collapsed))
        .child(icon(&icons::COMMENT, 16.).color(p.icon_muted))
        .child(
            text(title.to_owned())
                .font(AUTHOR)
                .color(p.text)
                .shrink()
                .min_w(0.)
                .truncate_fade(),
        )
        .child(text(count.to_string()).font(META).color(p.muted))
}

fn author(name: &str, mine: bool) -> El {
    let label = if mine { card::you() } else { name };
    text(label.to_owned()).help(format!("@{name}"))
}

fn reply_header(p: &Pal, reply: &Reply) -> El {
    row()
        .center_y()
        .gap(6.)
        .grow(1.)
        .min_w(0.)
        .child(
            author(&reply.author, reply.mine)
                .font(AUTHOR)
                .color(if reply.mine { card::you_ink(p) } else { p.text })
                .shrink()
                .min_w(0.)
                .truncate_fade(),
        )
        .children(reply.time.as_ref().map(|t| card::meta(p, t)))
}

impl Card {
    pub(super) fn view(&self, p: &Pal, a: &Annotation, press: &Press, missing: bool) -> (El, rune::Color) {
        let bind = |kind: &str, button: El| {
            press.attach(
                button,
                vec![
                    ("value", Data::String(a.id.clone())),
                    ("action", Data::String(kind.into())),
                ],
            )
        };
        let key = |kind: &str| format!("review-{kind}-{}", a.id);
        let tool =
            |kind: &str, title: &str, glyph| bind(kind, card::button(p, key(kind), title, glyph));
        let actions = card::tools()
            .children(
                self.reply
                    .as_ref()
                    .map(|label| tool("reply", label, &card::REPLY)),
            )
            .children(self.attach.unwrap_or(true).then(|| tool(
                "attach",
                opencode_i18n::t!("rune.review.attachToChat"),
                &opencode_ui::ask_ai::STARS,
            )))
            .child(tool("menu", &self.actions, &icons::OUTLINE_DOTS));
        let ink = if a.mine { card::you_ink(p) } else { p.text };
        let logo = card::forge::logo(p, &self.forge);
        let details = row()
            .min_w(0.)
            .shrink()
            .gap(6.)
            .center_y()
            .children(self.time.as_ref().map(|t| card::meta(p, t)))
            .children(self.outdated.as_ref().map(|label| {
                let badge = card::badge(p, p.warning, label, arrow(p, self.original.is_some()))
                    .key(key("original"))
                    .role("button")
                    .focusable(true)
                    .label(label.clone())
                    .expanded(self.original.is_some())
                    .hover(p.hover);
                bind("original", badge)
            }));
        let mut card = card::frame_with_author(
            p, key("note"), ink, logo, author(&a.heading, a.mine), details, actions,
        );
        if let Some(original) = &self.original {
            card = card.child(
                text(original.clone())
                    .font(META)
                    .color(p.muted)
                    .wrap_anywhere(),
            );
        } else if missing {
            card = card.child(
                text(opencode_i18n::t!(
                    "rune.review.contextFallback",
                    line = a.end_line
                ))
                .font(META)
                .color(p.muted),
            );
        }
        card = card.child(card::body(p, a.body.clone()));
        if let Some(label) = &self.toggle {
            let disclosure = row()
                .center_y()
                .gap(4.)
                .child(arrow(p, self.expanded.unwrap_or_default()))
                .child(text(label.clone()).font(UI_SMALL).color(p.muted));
            card = card.child(bind(
                "replies",
                disclosure
                    .key(key("replies"))
                    .role("button")
                    .focusable(true)
                    .label(label.clone())
                    .expanded(self.expanded.unwrap_or_default())
                    .h(22.)
                    .radius(4.)
                    .hover(p.hover),
            ));
        }
        for reply in self.replies.iter().flatten() {
            card = card.child(
                col()
                    .w_full()
                    .pt(7.)
                    .gap(4.)
                    .border_sides([1., 0., 0., 0.], p.border)
                    .child(reply_header(p, reply).w_full())
                    .child(card::body(p, reply.body.clone())),
            );
        }
        (card, ink)
    }
}
