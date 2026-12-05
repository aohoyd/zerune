use super::*;

/// Zeron's ds/session_row.luau Corner reveals Archive over an idle row's trailing edge.
/// OpenCode tabs also have Close, so their archive action sits immediately before it.
pub(crate) fn archive_button(p: &Pal, target: &Target, mark: Option<TabItemStatus>, available: bool) -> Option<El> {
    if !available || matches!(mark, Some(TabItemStatus::Busy | TabItemStatus::Attention)) { return None; }
    static ARCHIVE: Icon = Icon {
        name: "session-archive", view: 16.0,
        body: r#"<path d="M2 3h12v3H2zM3.5 6v7h9V6M6.5 8.5h3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" stroke-linecap="round"/>"#,
    };
    let (server, id) = (target.server.clone(), target.id.clone());
    let button = row().key(format!("archive-{id}")).role("button").label_static(opencode_i18n::t!("common.archive"))
        .help(opencode_i18n::t!("common.archive")).focusable(true).focus_inset(p).size(20.0,20.0)
        .center().radius(4.0).hover(p.hover).press(p.pressed)
        .hover_motion(session_view::style::INSTANT, session_view::style::INSTANT)
        .on_press(move |s: &mut App, tx: &mut rune::Tx| {
            crate::servers::runtime::with_server(s, &server, |s| {
                if !s.subtree_busy(&id) && s.session(&id).is_some_and(|info| info.archived().is_none()) {
                    s.archive_session(&id, tx);
                }
            });
        }).child(icon(&ARCHIVE,14.0).color(p.icon_muted));
    Some(session_view::style::hover_reveal(button))
}
