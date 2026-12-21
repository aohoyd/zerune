//! Zerune additions to packages/desktop/apps/desktop/src/shell/navigation/customize.rs.
use crate::{App, session::inbox::archive::ChatKind};
use opencode_feature_settings::new_navigation::{NavigationSettings, RowDetails};
use opencode_i18n::t;
use opencode_ui::popup::{Item, Menu};
mod archive;
mod disclosure;
pub(super) mod guides;
pub(crate) mod pins;
pub(super) use disclosure::{route_changed, toggle};
pub(crate) mod row;
mod tree;
pub(super) use archive::footer;
use opencode_kit::{model::SessionInfo, servers::ServerKey};
pub use tree::Footer;
pub(super) use tree::{arrange, branch, exclude_archived, page_key, selection_can_repage};

/// Keep delegated chats eligible for the existing bounded child budget even
/// when folded. Losing the last child would also remove the parent's chevron.
pub(crate) fn retained_parents<'a>(
    s: &'a App,
    server: &'a ServerKey,
    list: &'a [SessionInfo],
) -> std::collections::HashSet<&'a str> {
    use crate::subagents::SubagentsHost;
    let mut parents: std::collections::HashSet<_> = super::subagents::expanded(s, server).collect();
    if server.is_sidecar() && rune::Tracked::untracked(&s.settings).new_navigation.projects() {
        for info in list {
            if let Some(parent) = info.parent.as_deref()
                && !parents.contains(parent)
                && s.editable_child(&info.id)
            {
                parents.insert(parent);
            }
        }
    }
    parents
}

pub(super) fn draft_owner(s: &App, tab: &crate::tabs::Tab) -> Option<Box<str>> {
    if !s.settings.new_navigation.projects() {
        return None;
    }
    if &tab.server == crate::servers::runtime::active(s) {
        return s.project_at(&tab.directory).map(|p| p.id.as_str().into());
    }
    s.checkout
        .parked_project_for_dir(&tab.server, None, &tab.directory)
        .map(|p| Box::from(p.id.as_str()))
}

pub(super) fn chat_kind(s: &App, server: &ServerKey, info: &SessionInfo) -> Option<ChatKind> {
    let nav = &s.settings.new_navigation;
    if !nav.projects() {
        return Some(if info.parent.is_none() { ChatKind::Root } else { ChatKind::Agent });
    }
    #[cfg(not(target_arch = "wasm32"))]
    if server == crate::servers::runtime::active(s)
        && crate::session::agents::native_sessions::ids(s)
            .and_then(|ids| ids.journal(&info.id))
            .is_some_and(|id| s.session_untracked(id).is_some())
    {
        return None;
    }
    // The local journal replays archiveChanged on the child itself. Keep that
    // row available to Archived without adding it to the server's root archive.
    let kind = ChatKind::of(s, server, info);
    (kind.owns_archive() || (nav.subagents && !info.is_archived())).then_some(kind)
}

pub(super) fn activity(s: &App, info: &SessionInfo) -> Option<i64> {
    if s.settings.new_navigation.projects() {
        info.archived().get()
    } else {
        None
    }
}

pub(super) fn options(menu: Menu, nav: &NavigationSettings) -> Menu {
    menu.item(
        Item::new("navv:toggle:count", t!("rune.navigation.row.count"))
            .checked(nav.show_count)
            .keep_open(),
    )
    .item(Item::new("navv:add-project", t!("desktop.menu.openProject")))
    .item(Item::new("navv:project-layout", t!("navigation.layout.title")))
    .items(
        nav.project_layout()
            .map(|_| Item::new("navv:project-default", t!("navigation.layout.reset"))),
    )
    .item(
        Item::new("navv:toggle:agents", t!("navigation.setting.subagents.title"))
            .checked(nav.subagents)
            .keep_open(),
    )
    .item(
        Item::new("navv:toggle:tray", t!("navigation.setting.runningAtBottom.title"))
            .checked(nav.running_tray())
            .keep_open(),
    )
}

pub(super) fn pick(s: &mut App, key: &str, tx: &mut rune::Tx) -> bool {
    match key {
        "add-project" => s.open_project_dialog(tx),
        "project-layout" => super::layout_editor::open(s, tx),
        "project-default" => s.change_settings(|x| x.new_navigation.row_details = RowDetails::Compact),
        "toggle:agents" => s.change_settings(|x| x.new_navigation.subagents ^= true),
        "toggle:tray" => s.change_settings(|x| x.new_navigation.running_at_bottom ^= true),
        _ => return false,
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn visible_checkout_dirs(s: &App) -> std::collections::HashSet<String> {
    use super::model::Row;
    let here = crate::servers::runtime::active(s);
    let (_, view) = super::cached_view(s);
    view.sections
        .iter()
        .flat_map(|sec| sec.rows.iter())
        .filter_map(|row| {
            let Row::Session(sr) = row else { return None };
            let n = &sr.session;
            (&n.server == here && std::path::Path::new(&*n.directory).is_absolute()).then(|| n.directory.to_string())
        })
        .collect()
}

pub(crate) fn selected<'a>(s: &'a App, id: &'a str) -> &'a str {
    use crate::subagents::SubagentsHost;
    let nav = &s.settings.new_navigation;
    if !nav.projects() {
        return s.root_of(id);
    }
    if let Some(parent) = disclosure::folded_parent(s, id) {
        return parent;
    }
    if nav.subagents
        && !s
            .session_untracked(id)
            .is_some_and(|i| crate::view::is_automation(&i.title))
    {
        return id;
    }
    s.ancestors(id)
        .find(|ancestor| {
            s.editable_child(ancestor) || s.session_untracked(ancestor).is_some_and(|i| i.parent.is_none())
        })
        .unwrap_or(id)
}

pub(crate) fn open_archive(
    s: &mut App,
    uid: &str,
    mode: crate::session::meta::open::OpenMode,
    tx: &mut rune::Tx,
) -> bool {
    use super::model::{Row, SectionHeading};
    if !s.settings.new_navigation.projects() {
        return false;
    }
    let (_, view) = super::cached_view(s);
    let Some(sec) = view
        .sections
        .iter()
        .find(|sec| matches!(sec.heading, Some(SectionHeading::Archive)))
    else {
        return false;
    };
    let Some(Row::Session(sr)) = sec.rows.iter().find(|row| row.uid() == uid) else {
        return false;
    };
    crate::servers::runtime::switch(s, &sr.session.server);
    s.open_inbox_session_mode(uid, mode, tx);
    true
}

pub(super) fn pin_folds(
    s: &App,
    mut folded: std::rc::Rc<std::collections::HashSet<String>>,
) -> std::rc::Rc<std::collections::HashSet<String>> {
    use crate::tabs::pins::{self, PinItem};
    if s.settings.new_navigation.projects() {
        let doc = &pins::state(s).doc;
        for item in &doc.items {
            if let PinItem::Group(group) = item
                && doc.collapsed.get(&group.id) == Some(&true)
            {
                for pin in &group.sessions {
                    if !self::pins::keeps_group_open(s, pin) {
                        std::rc::Rc::make_mut(&mut folded).insert(super::nav_key(&pin.server, &pin.session_id));
                    }
                }
            }
        }
    }
    folded
}

// Project headers stay available for New session even when every chat moved to pins.
pub(super) fn inventory(
    s: &App,
    projects: std::rc::Rc<[super::model::NavProject]>,
    drafts: &[super::model::NavDraft],
) -> std::rc::Rc<[super::model::NavProject]> {
    if !s.settings.new_navigation.projects() {
        return projects;
    }
    let here = crate::servers::runtime::active(s);
    let used: rustc_hash::FxHashSet<_> = s.used_projects().into_iter().map(|p| p.id.as_str()).collect();
    projects
        .iter()
        .filter(|p| {
            (&p.server == here && used.contains(&*p.id) && !s.is_project_closed(&p.id))
                || drafts
                    .iter()
                    .any(|d| d.server == p.server && d.project_id.as_deref() == Some(&p.id))
        })
        .cloned()
        .collect()
}

pub(super) fn open_project(p: &opencode_ui::palette::Pal) -> rune::El {
    crate::view::home::projects::icon_button(
        p,
        "panel-add-project",
        t!("desktop.menu.openProject"),
        &rune_theme_opencode::icons::PLUS,
        None,
    )
    .help(t!("desktop.menu.openProject"))
    .on_press(|s: &mut App, tx: &mut rune::Tx| s.open_project_dialog(tx))
}

pub(super) fn order_children(rows: &mut [std::rc::Rc<super::model::NavSession>], sessions: &[SessionInfo]) {
    if !rows.iter().any(|row| row.parent_id.is_some()) {
        return;
    }
    let created: rustc_hash::FxHashMap<_, _> = sessions
        .iter()
        .filter(|info| info.parent.is_some())
        .map(|info| (info.id.as_str(), info.created))
        .collect();
    let mut children: Vec<_> = rows.iter().filter(|row| row.parent_id.is_some()).cloned().collect();
    children.sort_unstable_by(|a, b| {
        created
            .get(a.id.as_str())
            .cmp(&created.get(b.id.as_str()))
            .then_with(|| a.id.cmp(&b.id))
    });
    for (row, child) in rows.iter_mut().filter(|row| row.parent_id.is_some()).zip(children) {
        *row = child;
    }
}

// Native checkouts already use the agent watch service. Remote rows use the
// upstream branch cache with the visible directories from the last frame.
pub(super) fn remote_branches(s: &App) -> Option<bool> {
    let nav = &s.settings.new_navigation;
    if !nav.projects() {
        return None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(&*s.source,crate::Source::Live{server,..} if server.is_local()) {
        return Some(false);
    }
    Some(
        !s.narrow()
            && nav.project_layout().is_none_or(|layout| {
                !layout
                    .hidden
                    .contains(&opencode_feature_settings::row_layout::RowItem::Branch)
            }),
    )
}

pub(super) fn selection_moves_pins(s: &App) -> bool {
    s.settings.new_navigation.projects() && crate::tabs::pins::state(s).doc.collapsed.values().any(|&v| v)
}

pub(super) fn draft_menu(s: &App, wrap: rune::El, draft: &super::model::DraftRow) -> rune::El {
    if !s.settings.new_navigation.projects() {
        return wrap;
    }
    let uid = draft.uid.clone();
    wrap.on_secondary_press(move |s: &mut App, press, tx| {
        let uid = uid.clone();
        let menu =
            Menu::new(t!("sidebar.inbox.section.drafts")).item(Item::new("discard", t!("sidebar.inbox.discardDraft")));
        opencode_ui::popup::open(s, menu, press, tx, move |s: &mut App, picked, tx| {
            if picked == Some("discard") {
                s.close_tab(&uid, tx);
            }
        })
    })
}

pub(super) fn session_actions(
    s: &mut App,
    menu: Menu,
    server: &ServerKey,
    id: &str,
    regenerating: bool,
    action: super::row_actions::ArchiveAction,
) -> Menu {
    use super::row_actions::ArchiveAction;
    if !s.settings.new_navigation.projects() {
        return menu;
    }
    let eligible = crate::servers::runtime::with_server(s, server, |s| !s.subtree_busy(id)).unwrap_or(false);
    match action {
        ArchiveAction::Archive | ArchiveAction::ArchiveChild => menu
            .items((action == ArchiveAction::Archive).then(|| {
                Item::new("regenerate-title", t!("common.regenerateTitle")).enabled(!regenerating)
            }))
            .item(Item::new("archive", t!("common.archive")).enabled(eligible)),
        ArchiveAction::Unarchive => menu.item(Item::new("unarchive", t!("sidebar.inbox.unarchive"))),
        _ => menu,
    }
}

pub(super) fn archive_on(s: &mut App, server: &ServerKey, id: &str, tx: &mut rune::Tx) {
    crate::servers::runtime::with_server(s, server, |s| {
        if !s.subtree_busy(id) && s.session(id).is_some_and(|info| !info.is_archived()) {
            s.archive_session(id, tx);
        }
    });
}
