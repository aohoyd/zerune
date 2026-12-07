//! Zeron's pinned sessions, project accordions and archive. Pinned rows use the same
//! live tab strip and server-scoped pin order as packages/app/src/shell/titlebar/recent-sessions.tsx.

pub(crate) mod badge;
mod pinned;
mod listing;
pub(crate) use listing::visible_uids;
mod session_row;

pub(super) use pinned::pinned_item;

use session_row::{Indicator, corner_indicator, location};
use std::collections::{HashMap, HashSet};

use super::rows::{Lead, ghost_button, group_header, section_title};
use super::*;

pub(super) fn view(s: &App, p: &Pal) -> El {
    #[cfg(not(target_arch = "wasm32"))]
    s.kernel.slots.get(&crate::session::inbox::branches::requests::WATCHES).borrow_mut().begin_view();
    let listing = listing::Listing::read(s);
    let order = listing.uids(s);
    let listing::Listing { pins, sections, archived } = listing;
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
            &order,
        ));
    }
    let add = super::super::home::projects::icon_button(p, "panel-add-project", t!("desktop.menu.openProject"), &ic::PLUS, false)
        .help(t!("desktop.menu.openProject")).on_press_tx(|s: &mut App, tx| s.open_project_dialog(tx));
    list = list.child(row().w_full().center_y().child(el().grow(1.0).child(section_title(p, "projects-heading", t!("home.projects")))).child(add));
    let mut position = pins.len();
    for section in sections {
        let project = section.project;
        let key = &section.key;
        let label = project.map_or_else(|| t!("sidebar.view.other").to_owned(), |p| p.name.clone());
        let header = group_header(
            s,
            p,
            key,
            label,
            project.map_or(Lead::Other, Lead::ProjectTile),
            false,
            false,
            section.collapsed,
            section.total,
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
        let first = position;
        position += section.visible.len();
        list = list.child(session_tree(s, p, section, first));
    }

    list = list.child(archive(s, p, archived, position));
    session_view::scroller::scroller("project-panel-scroll").build::<App>(p, col().grow(1.0).shrink().min_h(0.0), list)
}

// Zeron ds/sidebar.luau: GROUP_FIRST, more_fold, and emit_group. Expanded groups
// belong to this window and keep their choice across navigation and header folds.
const FIRST: usize = 5;
static EXPANDED: opencode_kernel::Slot<HashSet<String>> = opencode_kernel::Slot::new();

fn session_tree(s: &App, p: &Pal, section: listing::Section, position: usize) -> El {
    let listing::Section { key, visible, hidden, expanded, collapsed, .. } = section;
    let pager = !collapsed && hidden > 0;
    let mut tree = col().key(key.clone()).w_full();
    for (index, info) in visible.iter().enumerate() {
        tree = tree.child(session_row::project(s, p, info, !pager && index + 1 == visible.len(), position + index));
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

fn archive(s: &App, p: &Pal, archive: Vec<&SessionInfo>, position: usize) -> El {
    let expanded = s.kernel.slots.get(&crate::restore::RESTORE).inbox.archived_expanded;
    let toggle = row().key("project-archive").role("button").label(t!("sidebar.inbox.section.archived"))
        .expanded(expanded).w_full().px(8.0).h(28.0).center_y().focus_inset(p).radius(6.0).hover(p.hover)
        .child(text(t!("sidebar.inbox.section.archived")).font(UI_MED).color(p.faint).grow(1.0))
        .child(text(archive.len().to_string()).font(UI_SMALL).color(p.faint))
        .on_press_tx(|s: &mut App, tx| { tx.instant(); s.toggle_inbox_archived(); });
    let mut list = col().w_full().child(toggle);
    if expanded {
        for (index, session) in archive.into_iter().enumerate() {
            let uid = crate::tabs::session_uid(crate::servers::runtime::active(s), &session.id);
            let selected = session_selected(s, &session.id);
            let restore_id = session.id.clone();
            let vendor = vendor(s, session);
            let mark = session_row::shortcut_mark(s, p, session, position + index).or_else(|| vendor.as_ref().map(|(id, _)| opencode_ui::widgets::provider_mark(id, p.icon_muted)));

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

// The Projects scene shows both forge badges without contacting either forge.
use crate::session::inbox::branches::change_request::{Request, Status};
static SCENE_REQUESTS: opencode_kernel::Slot<HashMap<String, Request>> = opencode_kernel::Slot::new();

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
        let mut requests = HashMap::new();
        for info in s.sessions.iter().filter(|info| info.parent.is_none()) {
            if requests.contains_key(&info.directory) { continue; }
            let gitlab = !requests.is_empty();
            requests.insert(info.directory.clone(), Request {
                gitlab, number: if gitlab { 42 } else { 123 },
                status: if gitlab { Status::Merged } else { Status::Open },
                title: info.title.clone(),
                url: if gitlab { "https://gitlab.example.com/team/project/-/merge_requests/42" }
                    else { "https://github.com/example/project/pull/123" }.into(),
            });
            if requests.len() == 2 { break; }
        }
        *s.kernel.slots.get_or_default(&SCENE_REQUESTS) = requests;
        let server = crate::servers::runtime::active(s).as_str().to_owned();
        for session in s.sessions.iter().filter(|i| i.parent.is_none()).take(2) {
            s.project_state.recent.pin(crate::view::sidebar::state::key(&server, &session.id));
        }
    }),
]);
