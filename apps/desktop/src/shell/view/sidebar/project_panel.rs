//! Zeron's pinned sessions, project accordions and archive. Pinned rows use the same
//! live tab strip and server-scoped pin order as packages/app/src/shell/titlebar/recent-sessions.tsx.

mod pinned;
mod session_row;

pub(super) use pinned::pinned_item;

use session_row::{Indicator, corner_indicator, location};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use super::rows::{Lead, ghost_button, group_header, section_title};
use super::*;

pub(super) fn view(s: &App, p: &Pal) -> El {
    let (pins, sessions) = recent::sessions(s);
    let server = crate::servers::runtime::active(s);
    let mut list = col().key("project-panel-list").w_full().gap(3.0);
    if !pins.is_empty() {
        let ids = pins.iter().map(|session| session.id.clone()).collect();
        list = list.child(section_title(p, "pinned-title", t!("sidebar.recent.pinned"))).child(recent::pinned_strip(
            s,
            p,
            "project-pinned",
            &pins,
            ids,
            &s.nav_order(),
        ));
    }
    let add = super::super::home::projects::icon_button(p, "panel-add-project", t!("desktop.menu.openProject"), &ic::PLUS, false)
        .help(t!("desktop.menu.openProject")).on_press_tx(|s: &mut App, tx| s.open_project_dialog(tx));
    list = list.child(row().w_full().center_y().child(el().grow(1.0).child(section_title(p, "projects-heading", t!("home.projects")))).child(add));
    let mut groups = HashMap::<Option<(&str, &str)>, Vec<&SessionInfo>>::new();
    for session in sessions {
        let project = s.project_for_session(session);
        groups.entry(project.map(|p| (p.id.as_str(), p.directory.as_str()))).or_default().push(session);
    }
    // Zeron ds/sidebar.luau: ordered() and by_recency(). Rank by conversation
    // activity; project.active is also touched by navigation. Stable sorts keep
    // inventory order on ties. Pins already have their own manual order above.
    let used: HashSet<_> = s.used_projects().into_iter().map(|p| (p.id.as_str(), p.directory.as_str())).collect();
    let projects = s.projects.iter().filter(|p| used.contains(&(p.id.as_str(), p.directory.as_str())));
    let mut sections: Vec<_> = projects.map(Some).chain(std::iter::once(None)).filter_map(|project| {
        let id = project.map(|p| (p.id.as_str(), p.directory.as_str()));
        let mut sessions = groups.remove(&id).unwrap_or_default();
        sessions.sort_by_cached_key(|info| Reverse(s.recent_page.active_ms(info)));
        (project.is_some() || !sessions.is_empty()).then_some((project, sessions))
    }).collect();
    sections.sort_by_key(|(_, sessions)| Reverse(sessions.first().map(|info| s.recent_page.active_ms(info))));
    for (project, sessions) in sections {
        let key = format!("project-panel-{}-{}", server.as_str(), project.map_or("other", |p| &p.directory));
        let collapsed = s.project_state.customize.collapsed(&key);
        let label = project.map_or_else(|| t!("sidebar.view.other").to_owned(), |p| p.name.clone());
        let header = group_header(
            s,
            p,
            &key,
            label,
            project.map_or(Lead::Other, Lead::ProjectTile),
            false,
            false,
            collapsed,
            sessions.len(),
            project.map(|p| (p.directory.clone(), server.clone())),
        );
        let header = if let Some(project) = project {
            let id = project.id.clone();
            let close = super::super::home::projects::icon_button(p, &format!("{key}-close"), t!("dialog.server.menu.hide"), &ic::XMARK_SMALL, false)
                .focusable(true).focus_inset(p).fill(p.bg_base)
                .help(t!("dialog.server.menu.hide"))
                .on_press_tx(move |s: &mut App, tx| s.hide_project(&id, tx));
            // Same client-side removal as packages/app/src/home/projects/menu.tsx.
            // The rightmost slot already holds New session.
            header.hover_group_focus().child(session_view::style::hover_reveal(close).pin(None, Some(4.0), Some(28.0), None))
        } else {
            header
        };
        list = list.child(header);
        list = list.child(session_tree(s, p, key, sessions, collapsed));
    }

    list = list.child(archive(s, p));
    session_view::scroller::scroller("project-panel-scroll").build::<App>(p, col().grow(1.0).shrink().min_h(0.0), list)
}

// Zeron ds/sidebar.luau: GROUP_FIRST, more_fold, and emit_group. Expanded groups
// belong to this window and keep their choice across navigation and header folds.
const FIRST: usize = 5;
static EXPANDED: opencode_kernel::Slot<HashSet<String>> = opencode_kernel::Slot::new();

fn session_tree(s: &App, p: &Pal, key: String, sessions: Vec<&SessionInfo>, collapsed: bool) -> El {
    use crate::inbox_model::InboxStatus;
    let expanded = s.kernel.slots.try_get(&EXPANDED).is_some_and(|groups| groups.contains(&key));
    let selected = match &*s.route {
        Route::Session { id, .. } => Some(s.root_of(id)),
        _ => None,
    };
    let mut hidden = 0;
    let mut visible = Vec::new();
    for (index, info) in sessions.into_iter().enumerate() {
        if selected != Some(info.id.as_str()) && (collapsed || index >= FIRST) {
            let (status, _) = s.inbox_status(info);
            let idle = status == InboxStatus::Ready || (status == InboxStatus::Done && info.outcome.as_deref() == Some("interrupted"));
            if idle {
                hidden += 1;
                if collapsed || !expanded { continue; }
            }
        }
        visible.push(info);
    }

    let pager = !collapsed && hidden > 0;
    let mut tree = col().key(key.clone()).w_full();
    for (index, info) in visible.iter().enumerate() {
        tree = tree.child(session_row::project(s, p, info, !pager && index + 1 == visible.len()));
    }
    if pager {
        let label = if expanded { t!("sidebar.inbox.showLess").to_owned() } else { format!("{} ({hidden})", t!("sidebar.inbox.showMore")) };
        tree = tree.child(session_row::pager(p, &key, label, expanded).on_press_tx(move |s: &mut App, tx| {
            let groups = s.kernel.slots.get_or_default(&EXPANDED);
            if !groups.remove(&key) { groups.insert(key.clone()); }
            tx.instant();
        }));
    }
    tree
}

fn session_selected(s: &App, session: &str) -> bool {
    !s.settings_open() && matches!(&*s.route, Route::Session { id, server }
        if server == crate::servers::runtime::active(s) && s.root_of(id) == session)
}

fn archive(s: &App, p: &Pal) -> El {
    let expanded = s.kernel.slots.get(&crate::restore::RESTORE).inbox.archived_expanded;
    let mut archive: Vec<_> = s.sessions.iter().filter(|i| i.archived.is_some() && i.parent.is_none())
        .chain(s.inbox_archived().iter().filter(|i| s.session(&i.id).is_none())).collect();
    let toggle = row().key("project-archive").role("button").label(t!("sidebar.inbox.section.archived"))
        .expanded(expanded).w_full().px(8.0).h(28.0).center_y().focus_inset(p).radius(6.0).hover(p.hover)
        .child(text(t!("sidebar.inbox.section.archived")).font(UI_MED).color(p.faint).grow(1.0))
        .child(text(archive.len().to_string()).font(UI_SMALL).color(p.faint))
        .on_press_tx(|s: &mut App, tx| { tx.instant(); s.toggle_inbox_archived(); });
    let mut list = col().w_full().child(toggle);
    if expanded {
        archive.sort_by_key(|i| std::cmp::Reverse(i.archived));
        for session in archive {
            let uid = crate::tabs::session_uid(crate::servers::runtime::active(s), &session.id);
            let selected = session_selected(s, &session.id);
            let restore_id = session.id.clone();
            let vendor = vendor(s, session);
            let mark = vendor.as_ref().map(|(id, _)| opencode_ui::widgets::provider_mark(id, p.icon_muted));

            let age = crate::inbox_model::age(crate::inbox_model::InboxStatus::Ready, session.archived, *s.now_ms);
            let heading = row().w_full().center_y().gap(4.0)
                .child(text(session.title.as_str()).font(UI).color(if selected { p.text } else { p.muted }).grow(1.0).shrink().min_w(0.0)
                    .truncate_fade().dir(rune::Direction::Auto))
                .child(row().min_w(42.0).justify_end()
                    .children(age.map(|label| corner_indicator(Indicator::Age(label).view(p), true))));
            let title = col().grow(1.0).shrink().min_w(0.0)
                .child(heading)
                .child(location(s, p, session));
            let open = row()
                .key("open")
                .role("button")
                .label(session.title.as_str())
                .focus_selected(selected)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .h(48.0)
                .px(8.0)
                .center_y()
                .radius(6.0)
                .focus_inset(p)
                .hover(p.hover)
                .gap(6.0)
                .children(mark)
                .child(title)
                .on_press_tx(move |s: &mut App, tx| s.open_inbox_session(&uid, tx));
            let restore = super::super::home::projects::icon_button(p, "restore", t!("sidebar.inbox.unarchive"), &ic::ARROW_UNDO_DOWN, false)
                .focusable(true).focus_inset(p).help(t!("sidebar.inbox.unarchive"))
                .on_press_tx(move |s: &mut App, _| s.unarchive_session(&restore_id));
            let delete_id = session.id.clone();
            let delete = super::super::home::projects::icon_button(p, "delete", t!("common.delete"), &ic::XMARK_SMALL, false)
                .focusable(true).focus_inset(p).help(t!("common.delete"))
                .on_press_tx(move |s: &mut App, _| s.ask_delete(&delete_id));
            let open = if selected { open.fill(p.pressed) } else { open };
            let open = open.hover_group_focus()
                .child(session_view::style::hover_reveal(delete).pin(None, Some(6.0), Some(30.0), None))
                .child(session_view::style::hover_reveal(restore).pin(None, Some(6.0), Some(6.0), None));
            list = list.child(row().key(format!("archive-{}", session.id)).w_full().center_y().child(open));
        }
        list = list.child(ghost_button(p, "archive-search", t!("common.viewAll"), false).on_press_tx(|s: &mut App, tx| s.open_archived_search(tx)));
    }
    list
}

/// Native agent sessions store the harness on the session even before a model is recorded.
pub(super) fn vendor<'a>(s: &App, info: &'a SessionInfo) -> Option<(&'a str, String)> {
    let provider = info.model.provider.as_str();
    if !provider.is_empty() {
        return Some((provider, s.composer_ext.pickers.provider_label(&info.model).unwrap_or_else(|| provider.to_owned())));
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::session::agents::managed(&info.id) {
        return match info.agent.as_str() {
            "codex" => Some(("openai", "OpenAI · Codex".into())),
            "claude-code" => Some(("anthropic", "Anthropic · Claude Code".into())),
            "opencode" => Some(("opencode", "OpenCode".into())),
            _ => None,
        };
    }
    None
}

/// Keep project artwork and explicit colors, with a stable colored initial for Projects.
pub(super) fn project_tile(s: &App, p: &Pal, project: &model::Project) -> El {
    let mut tile = project_icon::Project::from(project);
    if tile.color.is_empty() {
        let colors = ["blue", "cyan", "green", "purple", "orange", "pink"];
        let hash = project.directory.bytes().fold(0usize, |n, b| n.wrapping_mul(31).wrapping_add(b as usize));
        tile.color = colors[hash % colors.len()];
    }
    s.appearance_state.icons.view(&crate::icons::palette(p), tile, 18.0)
}

/// Keep the full label width at rest. The hover face ends before the overlaid actions;
/// truncate_fade only fades text that actually overflows that face.
pub(super) fn action_title(label: impl Fn() -> El, clearance: f32) -> El {
    let face = || label().grow(1.0).shrink().min_w(0.0).truncate_fade().dir(rune::Direction::Auto).a11y_hidden();
    let hover = row().key("action-title").w_full().pr(clearance).child(face());
    if session_view::style::hover_none() { return hover; }
    row().w_full().min_w(0.0)
        .child(face().group_opacity(1.0, 0.0))
        .child(hover.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)).group_opacity(0.0, 1.0))
}

rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("sidebar-project-panel", |s| {
        crate::scenes::open_scene(s);
        crate::scenes::side_tabs(s);
        s.settings.sidebar_organize = crate::settings::Organize::ProjectPanel;
        if let crate::Route::Session { id, server } = &*s.route
            && let Some(info) = s.session(id)
            && let Some(branch) = s.fixture_run.fixture["vcs"]["branch"]["current"].as_str()
        {
            let directory = info.directory.clone();
            s.sidebar_inbox.branches.updated(server, &directory, Some(branch.to_owned()));
        }
        let server = crate::servers::runtime::active(s).as_str().to_owned();
        for session in s.sessions.iter().filter(|i| i.parent.is_none()).take(2) {
            s.project_state.recent.pin(crate::view::sidebar::state::key(&server, &session.id));
        }
    }),
]);
