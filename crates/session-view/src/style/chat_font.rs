use super::{Color, MarkdownStyle, Pal, TextStyle, markdown_style_with_family};

pub fn bubble_font(dark: bool) -> TextStyle {
    opencode_ui::style::bubble_font(dark).family(opencode_ui::readability::chat_family())
}

pub fn markdown_style(p: &Pal, color: Color, width: f32) -> MarkdownStyle {
    markdown_style_with_family(p, color, width, opencode_ui::readability::chat_family())
}

pub(super) fn thought_style(p: &Pal) -> MarkdownStyle {
    let family = opencode_ui::readability::chat_family();
    let heading = super::reasoning::THOUGHT.family(family);
    markdown_style(p, p.muted, super::content_w() - 48.0)
        .body_font(super::reasoning::thought_font().family(family))
        .heading_font(1, heading).heading_font(2, heading).heading_font(3, heading).heading_font(4, heading)
}

/// In packages/desktop/crates/session-view/src/timeline/parts_ui.rs, centering
/// a 560 pt paragraph inside the wider table row moves its start past the
/// ordinary reply margin. Keep the document in the chat column and let only
/// top-level tables use the extra space on both sides.
pub(super) fn align_reply_tables(
    p: &Pal,
    md: rune_kit::Markdown,
    reply_width: Option<f32>,
) -> (rune_kit::Markdown, Option<f32>) {
    use opencode_ui::readability::{TableWidth, table_width};
    let Some(width) = reply_width else { return (md, None) };
    let column = super::content_w();
    if !p.readable || column <= 560.0 || width <= column || table_width() != TableWidth::BleedSymmetric {
        return (md, None);
    }
    // Rune Kit still caps the frame at the measured card width for short tables.
    let md = md.table_frame_key(width.to_bits()).table_frame(move |card, frame| {
        if frame.top_level { card.w(width).self_center() } else { card }
    });
    (md, Some(column))
}
