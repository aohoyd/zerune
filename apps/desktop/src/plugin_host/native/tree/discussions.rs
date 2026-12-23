use super::{Color, El, MONO_COUNT, Pal, ROW_H, chrome, el, icon, row, text, tree_icons};
use rune_kit::diff::FileStatus;
use rune_theme_opencode::icons;

// Keep the 28 pt rows from packages/desktop/apps/desktop/src/plugin_host/native/tree.rs.
// With a 200 pt sidebar, reserve space for the label and both trailing columns.
fn entry(p: &Pal, name: &str, depth: u32, selected: bool, lead: El, color: Color) -> El {
    row()
        .w_full().h(ROW_H)
        .pl(8. + depth.min(4) as f32 * 10.).pr(8.)
        .center_y().radius(6.)
        .fill(if selected { p.pressed } else { Color::TRANSPARENT })
        .hover(if selected { p.pressed } else { p.hover })
        .role("treeitem").label(name).level(depth + 1).focus_selected(selected)
        .child(lead)
        .child(text(opencode_ui::one_line::one_line(name).into_owned())
            .ml(6.).font(chrome::PIERRE).color(color).grow(1.).shrink().min_w(0.).truncate_fade())
}

pub(super) fn folder(p: &Pal, name: &str, path: &str, depth: u32, open: bool, selected: bool) -> El {
    let lead = icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 16.)
        .color(if selected { p.text } else { p.icon_muted }).offset(0., 1.);
    entry(p, name, depth, selected, lead, if selected { p.text } else { p.muted })
        .expanded(open).help(path)
}

pub(super) fn file(p: &Pal, name: &str, path: &str, depth: u32, selected: bool, comments: Option<&String>, kind: Option<&String>) -> El {
    let glyph = tree_icons::file(name);
    let status = match kind.map(String::as_str) {
        Some("add") => Some(("A", p.success, chrome::status_label(FileStatus::Added))),
        Some("del") => Some(("D", p.danger, chrome::status_label(FileStatus::Deleted))),
        Some("mix") => Some(("M", p.warning, chrome::status_label(FileStatus::Modified))),
        Some("rename") => Some(("R", p.info, opencode_i18n::t!("ui.patch.action.moved"))),
        _ => None,
    };
    // As in packages/desktop/apps/desktop/src/plugin_host/native/tree.rs, announce
    // the localized change once on the tree item and keep its badge decorative.
    let mut item = entry(p, name, depth, selected, icon(glyph.icon(), 16.).color(glyph.color(p.dark)), p.text);
    if let Some((_, _, spoken)) = status {
        item = item.label(format!("{name}, {spoken}"));
    }
    item.help(path)
        .children(comments.filter(|n| !n.is_empty() && *n != "0").map(|n| {
            row().ml(5.).gap(3.).center_y()
                .child(icon(&rune_theme_opencode::icons::COMMENT, 13.).color(p.icon_muted))
                .child(text(n.as_str()).font(MONO_COUNT).color(p.muted))
        }))
        .child(el().w(16.).ml(6.).center().a11y_hidden().children(status.map(|(letter, color, _)| {
            text(letter).font(rune::TextStyle::new(11., 550.).lh(15.)).color(color)
        })))
}
