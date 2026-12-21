//! Add a comment to a settled timeline or Markdown selection.

use opencode_ui::virtual_key::with_prefixed_key;
use rune::{Cx, El, TextStyle, Transition, Tx, icon, row, text};
use session_view::composer::composer_fill;
use session_view::palette::{Elevate as _, Pal};

use super::{OUTLINE_QUOTE, QuoteHost, comment, machine};
use crate::selection_composer as composer;
use opencode_ui::compact_comment::selection as ui;

/// Short selections prefer the space above the text.
const SHORT_LINES: f32 = 3.0;

const BUTTON: TextStyle = TextStyle::new(13.0, 530.0).lh(20.0).tracking(-0.04);
const TOO_LONG: TextStyle = TextStyle::new(12.0, 440.0).lh(16.0);

/// The header is optional, even in a wide window. Assuming HEADER_H like
/// packages/desktop/features/annotations/src/quote/editor/layout.rs can clip
/// the editor for the first message when the header is absent.
pub(crate) fn timeline_view<H>(cx: &Cx<H>, session: &str) -> Option<[f32; 4]> {
    let [x, y, w, h] = with_prefixed_key("scroll-", session, |k| cx.window_layout(k))?;
    let top = y + cx.layout_size("header-spacer").map_or(0.0, |size| size[1]);
    let dock = cx.window_layout("composer-dock").or_else(|| cx.window_layout("dock"));
    let bottom = dock.map_or(y + h, |d| d[1].min(y + h));
    Some([x, top, w, (bottom - top).max(0.0)])
}

/// Like packages/desktop/features/annotations/src/quote/bar.rs, wait for
/// measured text. A settling prior offer cannot act on the new selection.
pub fn toolbar<H: QuoteHost + 'static>(s: &H, p: &Pal, cx: &mut Cx<H>) -> Option<El> {
    let q = s.quotes();
    let machine::Toolbar::Shown(offer) = &q.toolbar else { return None };
    let heard = q.selection.as_ref()?;
    if heard.server.as_ref() != s.selection_server()
        || (heard.server.is_some() && !composer::can_offer(s))
        || !super::origin_valid(s, &offer.session, &offer.origin) {
        return None;
    }
    let rects = cx.selection_rects();
    let pane = match &offer.origin {
        super::Origin::Timeline => timeline_view(cx, &offer.session)?,
        super::Origin::MarkdownFile { scroll_key, .. } => cx.window_layout(scroll_key)?,
    };
    let first = rects.first()?;
    let last = rects.last()?;
    let short = last[1] + last[3] - first[1] < first[3] * (SHORT_LINES + 0.5);
    let preferred = if short || offer.backward { ui::Side::Above } else { ui::Side::Below };
    let layout = composer::placement(cx, pane, &rects, preferred, None)?;
    // A long selection can begin in a row already evicted from the virtual list.
    *q.placed.borrow_mut() = heard.ident.iter().map(|(p, _)| p.as_str())
        .chain(heard.source.iter().map(rune::TextMark::path))
        .filter_map(|path| anchor_key(path, &offer.session, &offer.origin))
        .find_map(|path| {
            let at = cx.window_layout(&path)?;
            let bounds = match &offer.origin {
                super::Origin::Timeline => comment::Bounds::Timeline(offer.session.clone()),
                super::Origin::MarkdownFile { scroll_key, .. } => comment::Bounds::Element(scroll_key.clone()),
            };
            Some(comment::Anchor {
                bounds, path, short, backward: offer.backward,
                rects: rects.iter().map(|r| [r[0] - at[0], r[1] - at[1], r[2], r[3]]).collect(),
            })
        });
    if heard.server.is_none() {
        let size = cx.layout_size("quote-toolbar");
        let [w, h] = size.unwrap_or_default();
        return Some(bar_with::<H>(p, offer.truncated, |host, tx| super::add(host, !tx.mods().alt, tx))
            .absolute(layout.left + (layout.width - w) * 0.5, layout.top + (ui::OPENING - h) * 0.5)
            .unmirrored()
            .paint_contained_self()
            .opacity(if size.is_some() { 1.0 } else { 0.0 }));
    }
    let cfg = ui::Row {
        phase: if offer.truncated { ui::Phase::TooLong } else { ui::Phase::Offer },
        delivery: s.selection_delivery(composer::Kind::Quote),
        alt: s.selection_alt(),
        spellcheck: s.spellcheck(),
        source: &offer.text,
    };
    let act = std::rc::Rc::new(|host: &mut H, input, tx: &mut Tx| {
        composer::activate_watched(host, input, tx);
    });
    let size = cx.layout_size(ui::KEY);
    Some(ui::row(p, layout, cfg, act, |el, _| el, None)
        .on_any_press(move |host: &mut H, _, at, tx| {
            if composer::outside(size, at) { super::dismiss(host, tx); }
        }))
}

/// The element the quoted lines are measured from, which moves with them: the timeline row the
/// selected text lies in (`scroll-{session}/timeline/{row}`, a key path naming it alone), or a
/// rendered Markdown file's pane-scoped row (`mdr-`) / document (`mdf-`) key.
/// Its own last segment can't be: a table cell's or a code block's text is unkeyed (`…/c0/#0`),
/// so nothing answered to it and the editor lost its place by the text, and a paragraph's
/// `b0` names the first such block in any message.
fn anchor_key(path: &str, session: &str, origin: &super::Origin) -> Option<String> {
    if matches!(origin, super::Origin::MarkdownFile { .. }) {
        return path
            .rsplit('/')
            .find(|s| (s.starts_with("mdr-") && !s.ends_with("-inner")) || s.starts_with("mdf-"))
            .map(str::to_owned);
    }
    let scroll = format!("scroll-{session}");
    let mut segments = path.split('/').skip_while(|s| *s != scroll);
    Some(match (segments.next(), segments.next(), segments.next()) {
        (Some(_), Some("timeline"), Some(row)) if !row.starts_with('#') => format!("{scroll}/timeline/{row}"),
        _ => path.rsplit('/').next().unwrap_or(path).to_owned(),
    })
}

fn bar_button_shell(p: &Pal) -> El {
    row()
        .key("quote-add")
        .role("button")
        .label_static(opencode_i18n::t!("session.quote.addComment"))
        .help(opencode_i18n::t!("session.quote.addWithoutComment"))
        .help_keys([opencode_ui::keymap::modifier_label(rune::ChordMod::Alt)])
        .h(24.0)
        .px(9.0)
        .gap(6.0)
        .center_y()
        .radius(4.0)
        .child(icon(&OUTLINE_QUOTE, 16.0).color(p.text))
        .child(text(opencode_i18n::t!("session.quote.addComment")).font(BUTTON).color(p.text))
}

fn bar_frame_shell(p: &Pal, truncated: bool, button: El) -> El {
    row()
        .key("quote-toolbar")
        .role("toolbar")
        .label_static(opencode_i18n::t!("session.quote.actions"))
        .padding(2.0)
        .gap(2.0)
        .center_y()
        .radius(8.0)
        .fill(composer_fill(p))
        // --v2-elevation-raised.
        .elevate(p.raised)
        // It comes, goes and moves at once.
        .transition(Transition::none())
        .motion(rune::Spring::NONE)
        .opacity_motion(rune::Anim::INSTANT)
        // Pressing it leaves the selection, and the prompt's focus, where they are.
        .keeps_text_selection()
        .children(truncated.then(|| text(opencode_i18n::t!("session.quote.tooLong")).font(TOO_LONG).color(p.muted).px(8.0)))
        .child(button)
}

/// The Quote toolbar with `on` as its button's press: the timeline's, or a terminal's.
pub fn bar_with<S: 'static>(p: &Pal, truncated: bool, on: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    let mut button = bar_button_shell(p);
    button = if truncated {
        button.opacity(0.5)
    } else {
        button.hover(p.hover).press(p.pressed).on_press(on)
    };
    bar_frame_shell(p, truncated, button)
}
