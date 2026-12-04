//! Pinned project sessions use the Recent tab strip for drag, selection, and menus.
use super::*;
use rune_kit::shell::TabItem;

pub(in super::super) struct PinnedLabel {
    title: String,
    location: El,
    request: Option<El>,
    badge: Option<El>,
}

pub(in super::super) fn pinned_item<'a>(
    s: &App,
    p: &Pal,
    info: &'a SessionInfo,
    fallback_avatar: impl FnOnce() -> El,
    show_shortcut: bool,
) -> (TabItem<'a, App>, PinnedLabel) {
    let avatar = match vendor(s, info) {
        Some((provider, label)) if !show_shortcut => opencode_ui::widgets::provider_mark(provider, p.icon_muted).help(label),
        _ => fallback_avatar(),
    };
    let (mark, badge) = match Indicator::for_session(s, info, s.inbox_status(info)) {
        Indicator::Tab(status) => (Some(status), None),
        extra => (None, Some(extra.view(p))),
    };
    let item = TabItem::new(info.id.as_str(), "").avatar(avatar).subtitle("").status(mark);
    let label = PinnedLabel { request: badge::request_badge(s, p, info), title: crate::tabs::tab_title(&info.title), location: location(s, p, info), badge };
    (item, label)
}

impl PinnedLabel {
    pub(in super::super) fn decorate(self, slot: El, p: &Pal, muted: bool, editing: bool, has_archive: bool) -> El {
        let end = if self.badge.is_some() { 8.0 } else { 24.0 } + if muted { 22.0 } else { 0.0 };
        let title = (!editing).then(|| text(self.title.clone()).font(UI_MED).color(p.text).w_full().truncate_fade().dir(rune::Direction::Auto));
        let heading = row().pin(Some(30.0), Some(6.0), Some(end), None).center_y().gap(6.0)
            .child(el().grow(1.0).shrink().min_w(0.0).children(title))
            .children(self.request)
            .children(self.badge.map(|badge| corner_indicator(badge, has_archive)));
        slot.label(self.title).child(heading).child(row().pin(Some(30.0), Some(24.0), Some(8.0), None).child(self.location))
    }
}
