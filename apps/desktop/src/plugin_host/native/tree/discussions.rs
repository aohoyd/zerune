use super::*;

pub(super) fn badge(p: &Pal, count: Option<&String>) -> Option<El> {
    let count = count?;
    Some(
        row()
            .ml(5.)
            .gap(3.)
            .center_y()
            .child(icon(&rune_theme_opencode::icons::COMMENT, 13.).color(p.icon_muted))
            .child(text(count.clone()).font(MONO_COUNT).color(p.muted)),
    )
}
