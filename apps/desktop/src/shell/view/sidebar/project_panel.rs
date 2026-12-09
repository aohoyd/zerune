//! Zeron's pinned sessions, project accordions and archive. Pinned rows use the same
//! live tab strip and server-scoped pin order as packages/app/src/shell/titlebar/recent-sessions.tsx.

pub(crate) mod badge;
mod pinned;
mod listing;
pub(crate) use listing::visible_uids;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use listing::visible_checkout_dirs;
mod session_row;

pub(super) use pinned::pinned_item;
pub(super) use listing::SessionRow as PanelRow;
pub(super) fn pin_breaks(s: &App, p: &Pal, rows: &[PanelRow]) -> Vec<rune_kit::shell::TabBreak> {
    let mut at = 0;
    let mut breaks = Vec::new();
    for (position, row) in rows.iter().enumerate() {
        if row.depth == 0 { at += 1; continue; }
        let el = session_row::project(s, p, row, position, pinned::AVATAR_X);
        breaks.push(rune_kit::shell::TabBreak::new(format!("pin-child-{}", row.info.id), at, el, 48.0));
    }
    breaks
}

use session_row::{Indicator, corner_indicator, location};
use std::collections::{HashMap, HashSet};

use super::rows::{Lead, ghost_button, group_header, section_title};
use super::*;

pub(super) fn view(s: &App, p: &Pal) -> El {
    let listing = listing::Listing::read(s);
    let order = listing.uids(s);
    let listing::Listing { pins, pin_rows, unassigned, sections, archived } = listing;
    let server = crate::servers::runtime::active(s);
    let mut list = col().key("project-panel-list").w_full().gap(3.0);
    if !pins.is_empty() {
        let ids = pins.iter().map(|session| session.id.to_string()).collect();
        list = list.child(section_title(p, "pinned-title", t!("sidebar.recent.pinned"))).child(recent::pinned_strip(
            s,
            p,
            "project-pinned",
            &pins,
            ids,
            &order,
            Some(&pin_rows),
        ));
    }
    let mut position = pin_rows.len();
    if !unassigned.is_empty() {
        list = list.child(section_title(p, "project-drafts-title", t!("sidebar.inbox.section.drafts")));
        for tab in unassigned {
            list = list.child(session_row::draft(s, p, tab, position, None));
            position += 1;
        }
    }
    let add = super::super::home::projects::icon_button(p, "panel-add-project", t!("desktop.menu.openProject"), &ic::PLUS, false)
        .help(t!("desktop.menu.openProject")).on_press(|s: &mut App, tx: &mut rune::Tx| s.open_project_dialog(tx));
    list = list.child(row().w_full().center_y().child(el().grow(1.0).child(section_title(p, "projects-heading", t!("home.projects")))).child(add));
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
            None,
        );
        let header = if let Some(project) = project {
            let id = project.id.clone();
            let close = super::super::home::projects::icon_button(p, &format!("{key}-close"), t!("dialog.server.menu.hide"), &ic::XMARK_SMALL, false)
                .focusable(true).focus_inset(p).fill(p.bg_base)
                .help(t!("dialog.server.menu.hide"))
                .on_press(move |s: &mut App, tx: &mut rune::Tx| s.hide_project(&id, tx));
            // Same client-side removal as packages/app/src/home/projects/menu.tsx.
            // The rightmost slot already holds New session.
            header.hover_group_focus().child(session_view::style::hover_reveal(close).pin(None, Some(4.0), Some(28.0), None))
        } else {
            header
        };
        list = list.child(header);
        let first = position;
        position += section.drafts.len() + section.visible.len();
        list = list.child(session_tree(s, p, section, first));
    }

    list = list.child(archive(s, p, archived, position));
    session_view::scroller::scroller("project-panel-scroll").build::<App>(p, col().grow(1.0).shrink().min_h(0.0), list)
}

// Zeron ds/sidebar.luau: GROUP_FIRST, more_fold, and emit_group. Expanded groups
// belong to this window and keep their choice across navigation and header folds.
const FIRST: usize = 5;
static EXPANDED: opencode_kernel::Slot<HashSet<String>> = opencode_kernel::Slot::new();

#[derive(Clone, Copy)]
enum Branch { Expanded, Collapsed }

impl Branch {
    fn toggle(&mut self) {
        *self = match self { Self::Expanded => Self::Collapsed, Self::Collapsed => Self::Expanded };
    }
}

// A route-specific override lets users fold the current branch and reveals it
// again when they navigate into another descendant.
static BRANCHES: opencode_kernel::Slot<HashMap<String, (Branch, Option<String>)>> = opencode_kernel::Slot::new();

fn active_descendant(s: &App, parent: &str) -> Option<String> {
    match &*s.route {
        Route::Session { id, server } if server == crate::servers::runtime::active(s) && s.ancestors(id).skip(1).any(|p| p == parent) => Some(id.clone()),
        _ => None,
    }
}

fn branch_open(s: &App, parent: &str) -> bool {
    let active = active_descendant(s, parent);
    let key = crate::tabs::session_uid(crate::servers::runtime::active(s), parent);
    match s.kernel.slots.try_get(&BRANCHES).and_then(|b| b.get(&key)) {
        Some((Branch::Expanded, _)) => true,
        Some((Branch::Collapsed, when)) if *when == active => false,
        _ => active.is_some(),
    }
}

fn toggle(s: &mut App, parent: &str, tx: &mut Tx) {
    let key = crate::tabs::session_uid(crate::servers::runtime::active(s), parent);
    let active = active_descendant(s, parent);
    let mut branch = if branch_open(s, parent) { Branch::Expanded } else { Branch::Collapsed };
    branch.toggle();
    s.kernel.slots.get_or_default(&BRANCHES).insert(key, (branch, active));
    tx.instant();
}

pub(super) fn activate(s: &mut App, id: &str, branch: bool, tx: &mut Tx) {
    if branch && s.active_session_id() == Some(id) && !s.settings_open() { toggle(s, id, tx); }
    else { s.open(id, tx); }
}

fn session_tree(s: &App, p: &Pal, section: listing::Section, position: usize) -> El {
    let listing::Section { key, drafts, visible, hidden, expanded, collapsed, .. } = section;
    let pager = !collapsed && hidden > 0;
    let mut tree = col().key(key.clone()).w_full();
    let session_start = position + drafts.len();
    for (index, tab) in drafts.iter().enumerate() {
        let last = index + 1 == drafts.len() && visible.is_empty() && !pager;
        tree = tree.child(session_row::draft(s, p, tab, position + index, Some(last)));
    }
    for (index, entry) in visible.iter().enumerate() {
        tree = tree.child(session_row::project(s, p, entry, session_start + index, 38.0));
    }
    if pager {
        let label = if expanded { t!("sidebar.inbox.showLess").to_owned() } else { format!("{} ({hidden})", t!("sidebar.inbox.showMore")) };
        tree = tree.child(session_row::pager(p, &key, label, expanded).on_press(move |s: &mut App, tx: &mut rune::Tx| {
            let groups = s.kernel.slots.get_or_default(&EXPANDED);
            if !groups.remove(&key) { groups.insert(key.clone()); }
            tx.instant();
        }));
    }
    tree
}

pub(super) fn pinned_selection(s: &App, in_projects: bool) -> Option<&str> {
    if in_projects { return selected_session(s); }
    match &*s.route {
        Route::Session { id, server } if server == crate::servers::runtime::active(s) && !s.settings_open() => Some(s.root_of(id)),
        _ => None,
    }
}

fn selected_session(s: &App) -> Option<&str> {
    use crate::subagents::SubagentsHost;
    let Route::Session { id, server } = &*s.route else { return None };
    if s.settings_open() || server != crate::servers::runtime::active(s) { return None; }
    s.ancestors(id).find(|ancestor| s.editable_child(ancestor) || s.session(ancestor).is_some_and(|i| i.parent.is_none()))
}

fn session_selected(s: &App, session: &str) -> bool {
    selected_session(s) == Some(session)
}

fn archive(s: &App, p: &Pal, archive: Vec<&SessionInfo>, position: usize) -> El {
    let expanded = s.kernel.slots.get(&crate::restore::RESTORE).inbox.archived_expanded;
    let toggle = row().key("project-archive").role("button").label(t!("sidebar.inbox.section.archived"))
        .expanded(expanded).w_full().px(8.0).h(28.0).center_y().focus_inset(p).radius(6.0).hover(p.hover)
        .child(text(t!("sidebar.inbox.section.archived")).font(UI_MED).color(p.faint).grow(1.0))
        .child(text(archive.len().to_string()).font(UI_SMALL).color(p.faint))
        .on_press(|s: &mut App, tx: &mut rune::Tx| { tx.instant(); s.toggle_inbox_archived(); });
    let mut list = col().w_full().child(toggle);
    if expanded {
        for (index, session) in archive.into_iter().enumerate() {
            let uid = crate::tabs::session_uid(crate::servers::runtime::active(s), &session.id);
            let selected = session_selected(s, &session.id);
            let restore_id = session.id.clone();
            let vendor = vendor(s, session);
            let mark = session_row::shortcut_mark(s, p, session, position + index).or_else(|| vendor.as_ref().map(|(id, _)| opencode_ui::widgets::provider_mark(id, p.icon_muted)));

            let age = crate::inbox_model::age(crate::inbox_model::InboxStatus::Ready, session.archived().get(), *s.now_ms);
            let heading = row().w_full().center_y().gap(4.0)
                .child(text(session.title.as_ref()).font(UI).color(if selected { p.text } else { p.muted }).grow(1.0).shrink().min_w(0.0)
                    .truncate_fade().dir(rune::Direction::Auto))
                .child(row().min_w(42.0).justify_end()
                    .children(age.map(|label| corner_indicator(Indicator::Age(label).view(p), true))));
            let title = col().grow(1.0).shrink().min_w(0.0)
                .child(heading)
                .child(location(s, p, session));
            let open = row()
                .key("open")
                .role("button")
                .label(session.title.as_ref())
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
                .on_press(move |s: &mut App, tx: &mut rune::Tx| s.open_inbox_session(&uid, tx));
            let restore = super::super::home::projects::icon_button(p, "restore", t!("sidebar.inbox.unarchive"), &ic::ARROW_UNDO_DOWN, false)
                .focusable(true).focus_inset(p).help(t!("sidebar.inbox.unarchive"))
                .on_press(move |s: &mut App, _: &mut rune::Tx| s.unarchive_session(&restore_id));
            let delete_id = session.id.clone();
            let delete = super::super::home::projects::icon_button(p, "delete", t!("common.delete"), &ic::XMARK_SMALL, false)
                .focusable(true).focus_inset(p).help(t!("common.delete"))
                .on_press(move |s: &mut App, _: &mut rune::Tx| s.ask_delete(&delete_id));
            let open = if selected { open.fill(p.pressed) } else { open };
            let open = open.hover_group_focus()
                .child(session_view::style::hover_reveal(delete).pin(None, Some(6.0), Some(30.0), None))
                .child(session_view::style::hover_reveal(restore).pin(None, Some(6.0), Some(6.0), None));
            list = list.child(row().key(format!("archive-{}", session.id)).w_full().center_y().child(open));
        }
        list = list.child(ghost_button(p, "archive-search", t!("common.viewAll"), false).on_press(|s: &mut App, tx: &mut rune::Tx| s.open_archived_search(tx)));
    }
    list
}

/// Native agent sessions store the harness on the session even before a model is recorded.
pub(super) fn vendor<'a>(s: &App, info: &'a SessionInfo) -> Option<(&'a str, String)> {
    if let Some(model) = info.model.as_deref().filter(|m| !m.provider.is_empty()) {
        let provider = model.provider.as_str();
        return Some((provider, s.composer_ext.pickers.provider_label(model).unwrap_or_else(|| provider.to_owned())));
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

#[cfg(not(target_arch = "wasm32"))]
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
            s.sidebar_inbox.branches.updated_vcs(server, &directory, Some(branch.to_owned()), false);
        }
        let mut requests = HashMap::new();
        for info in s.sessions.iter().filter(|info| info.parent.is_none()) {
            if requests.contains_key(info.directory.as_str()) { continue; }
            let gitlab = !requests.is_empty();
            requests.insert(info.directory.clone(), Request {
                gitlab, number: if gitlab { 42 } else { 123 },
                status: if gitlab { Status::Merged } else { Status::Open },
                title: info.title.to_string(),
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
