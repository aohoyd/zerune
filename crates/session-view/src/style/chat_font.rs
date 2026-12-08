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
