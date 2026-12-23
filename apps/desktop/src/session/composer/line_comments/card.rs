//! Shared chrome for review notes. Keep the edit and menu gestures from
//! packages/desktop/features/annotations/src/line_comments/view.rs. Its
//! 400 pt bubble leaves saved notes misaligned with findings on the same diff.
use opencode_ui::palette::{Pal, over, token};
use rune::{Color, El, Icon, TextStyle, col, el, icon, row, text};
use rune_theme_opencode::icons;

pub(crate) mod forge;
pub(crate) mod highlight;

pub(super) fn label(key: &str, fallback: &'static str) -> &'static str {
    crate::plugin_host::sources::builtin_message("review", opencode_i18n::locale().id(), key)
        .unwrap_or(fallback)
}

pub(crate) const AUTHOR: TextStyle = TextStyle::new(13., 550.).lh(18.);
pub(crate) const META: TextStyle = TextStyle::new(12., 440.).lh(16.);
const BODY: TextStyle = TextStyle::new(13., 440.).lh(19.5);

static USER: Icon = Icon {
    name: "review-user",
    view: 16.,
    body: r#"<path d="M2.5 14c.5-5.8 10.5-5.8 11 0" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/><circle cx="8" cy="5" r="2.8" fill="none" stroke="currentColor" stroke-width="1.3"/>"#,
};
static AGENT: Icon = Icon {
    name: "review-agent",
    view: 16.,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"><rect x="1.5" y="4" width="13" height="10" rx="3"/><path d="M8 4V1M5.5 8v2M10.5 8v2"/></g>"#,
};
pub(crate) static REPLY: Icon = Icon {
    name: "review-reply",
    view: 16.,
    body: r#"<path d="M6.5 3 2.5 7l4 4M3 7h5c3.5 0 5.5 2 5.5 5.5" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub(crate) fn button(p: &Pal, key: String, title: &str, glyph: &'static Icon) -> El {
    el().key(key)
        .role("button")
        .focusable(true)
        .label(title.to_owned())
        .help(title.to_owned())
        .size(24., 24.)
        .center()
        .radius(5.)
        .hover(p.hover)
        .press(p.pressed)
        .child(icon(glyph, 16.).color(p.icon_muted))
}

pub(crate) fn tools() -> El {
    row().center_y().gap(3.)
}

pub(crate) fn body(p: &Pal, message: String) -> El {
    text(message)
        .w_full()
        .font(BODY)
        .color(p.text)
        .wrap_anywhere()
}

pub(crate) fn meta(p: &Pal, detail: &str) -> El {
    text(detail.to_owned())
        .font(META)
        .color(p.muted)
        .min_w(0.)
        .shrink()
        .truncate_fade()
}

pub(crate) fn badge(p: &Pal, ink: Color, title: &str, glyph: El) -> El {
    row()
        .min_w(0.)
        .shrink()
        .gap(3.)
        .center_y()
        .px(5.)
        .h(20.)
        .radius(4.)
        .fill(over(p.layer1, ink, 0.16))
        .help(title.to_owned())
        .child(glyph)
        .child(
            text(title.to_owned())
                .font(META)
                .color(ink)
                .min_w(0.)
                .shrink()
                .truncate_fade(),
        )
}

pub(crate) fn frame(
    p: &Pal,
    key: String,
    ink: Color,
    logo: El,
    name: &str,
    details: El,
    actions: El,
) -> El {
    frame_with_author(p, key, ink, logo, text(name.to_owned()), details, actions)
}

pub(crate) fn frame_with_author(
    p: &Pal,
    key: String,
    ink: Color,
    logo: El,
    name: El,
    details: El,
    actions: El,
) -> El {
    let identity = row()
        .grow(1.)
        .shrink()
        .min_w(0.)
        .center_y()
        .gap(7.)
        .child(logo)
        .child(
            name.font(AUTHOR)
                .color(ink)
                .shrink()
                .min_w(0.)
                .truncate_fade(),
        )
        .child(details);
    col()
        .key(key)
        .w_full()
        .min_w(0.)
        .px(12.)
        .pt(8.)
        .pb(10.)
        .gap(5.)
        .radius(8.)
        .fill(over(p.layer1, ink, 0.09))
        .border(
            1.,
            if p.forced {
                p.text
            } else {
                over(p.border, ink, 0.29)
            },
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(4.)
                .child(identity)
                .child(actions),
        )
}

pub(crate) fn you_ink(p: &Pal) -> Color {
    if p.forced {
        return p.text;
    }
    // The info token can be purple or amber in plugin themes. Check blue on
    // the tinted card, including a reply on another reviewer's neutral card.
    let blue = token(p.dark, if p.dark { "blue-400" } else { "blue-900" }).unwrap_or(p.info);
    let background = over(p.layer1, p.text, 0.09).luminance() + 0.05;
    for ink in [blue, over(blue, p.text, 0.35), over(blue, p.text, 0.7)] {
        let foreground = ink.luminance() + 0.05;
        if foreground.max(background) >= 4.5 * foreground.min(background) {
            return ink;
        }
    }
    p.text
}

pub(crate) fn you() -> &'static str {
    label("comments.you", "You")
}

// packages/desktop/features/annotations/src/line_comments/view.rs::card_v2
// binds edit to the entire shell. Give the Review header its own press so
// selecting it won't also open the editor. The text still inherits edit.
pub(crate) fn bind_header(mut card: El, bind: impl FnOnce(El) -> El) -> El {
    if let Some(header) = card.children.first_mut() {
        *header = bind(std::mem::replace(header, el()));
    }
    card
}

pub(crate) fn local(p: &Pal, key: String, actions: El) -> El {
    let ink = you_ink(p);
    frame(
        p,
        key,
        ink,
        icon(&USER, 16.).color(ink),
        you(),
        meta(p, label("comments.local", "Local")),
        actions,
    )
}

pub(crate) fn finding(
    p: &Pal,
    id: &str,
    heading: &str,
    severity: Option<&str>,
    context: Option<El>,
    message: String,
    actions: El,
) -> El {
    finding_with_ink(p, id, heading, severity, context, message, actions).0
}

pub(crate) fn finding_with_ink(
    p: &Pal,
    id: &str,
    heading: &str,
    severity: Option<&str>,
    context: Option<El>,
    message: String,
    actions: El,
) -> (El, Color) {
    let key = format!("review-note-{id}");
    let Some(level) = severity else {
        // Custom diff providers supply their own author and visibility labels.
        let card = frame(
            p,
            key,
            p.info,
            icon(&USER, 16.).color(p.info),
            heading,
            el(),
            actions,
        )
        .children(context)
        .child(body(p, message));
        return (card, p.info);
    };
    let (ink, title, prefix) = match level {
        "critical" => (
            p.danger,
            label("comments.critical", "Critical"),
            "[CRITICAL]",
        ),
        "warning" => (p.warning, label("comments.warning", "Warning"), "[WARNING]"),
        _ => (p.info, label("comments.info", "Info"), "[INFO]"),
    };
    let name = heading
        .strip_suffix(title)
        .and_then(|h| h.strip_suffix(" · "))
        .unwrap_or(heading);
    let status = badge(
        p,
        ink,
        title,
        icon(
            if level == "info" {
                &icons::CIRCLE_EXCLAMATION
            } else {
                &icons::WARNING
            },
            13.,
        )
        .color(ink),
    );
    // The severity already lives in the header. Leave the stored finding intact.
    let message = match message.strip_prefix(prefix).map(str::trim_start) {
        Some(rest) if !rest.is_empty() => rest.to_owned(),
        _ => message,
    };
    let card = frame(
        p,
        key,
        ink,
        icon(&AGENT, 16.).color(ink),
        name,
        status,
        actions,
    )
    .children(context)
    .child(body(p, message));
    (card, ink)
}
