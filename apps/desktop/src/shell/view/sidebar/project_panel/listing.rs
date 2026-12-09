//! Shared visible order for rendering and keyboard navigation. Official's
//! packages/app/src/shell/titlebar/recent-sessions.tsx numbers rows after the visible pins.
use super::{EXPANDED, FIRST};
use crate::{App, Route};
use crate::inbox_model::InboxStatus;
use opencode_kit::model::{Project, SessionInfo};
use opencode_servers::home::same_directory_key;
use std::cmp::Reverse;
use std::rc::Rc;
use std::collections::{HashMap, HashSet};

pub(in super::super) struct SessionRow<'a> {
    pub info: &'a SessionInfo,
    pub depth: usize,
    pub expanded: Option<bool>,
    pub count: usize,
    pub guides: u32,
    pub last: bool,
}

pub(super) struct Section<'a> {
    pub drafts: Vec<&'a crate::tabs::Tab>,
    pub project: Option<&'a Project>,
    pub key: String,
    pub collapsed: bool,
    pub expanded: bool,
    pub total: usize,
    pub hidden: usize,
    pub visible: Vec<SessionRow<'a>>,
}

pub(super) struct Listing<'a> {
    pub unassigned: Vec<&'a crate::tabs::Tab>,
    pub pins: Vec<&'a SessionInfo>,
    pub pin_rows: Vec<SessionRow<'a>>,
    pub sections: Vec<Section<'a>>,
    pub archived: Vec<&'a SessionInfo>,
}

impl<'a> Listing<'a> {
    pub(super) fn read(s: &'a App) -> Self {
        let order = GroupOrder::cached(s);
        let pins: Vec<_> = order.pins.iter().map(|&i| &s.sessions[i]).collect();
        let server = crate::servers::runtime::active(s);
        let selected = match &*s.route {
            Route::Session { id, server: owner } if owner == server => Some(s.root_of(id)),
            _ => None,
        };
        // Match draft eligibility and ordering in packages/app/src/shell/titlebar/inbox.tsx.
        let mut drafts_by_dir = HashMap::<String, Vec<_>>::new();
        let mut unassigned = Vec::new();
        for tab in s.tabs.iter().rev().filter(|tab| tab.is_draft() && (matches!(&*s.route, Route::Draft(id) if *id == tab.id) || s.draft_has_content(&tab.id))) {
            if &tab.server != server { continue; }
            let project = s.project_at(&tab.directory);
            let owner = project.filter(|project| order.groups.iter().any(|(index, _)| {
                index.is_some_and(|i| same_directory_key(&s.projects[i].directory) == same_directory_key(&project.directory))
            }));
            if let Some(owner) = owner {
                drafts_by_dir.entry(same_directory_key(&owner.directory)).or_default().push(tab);
            } else {
                unassigned.push(tab);
            }
        }
        // packages/app/src/shell/titlebar/sidebar-view.ts places children after
        // their parent. Projects exposes editable chats through a disclosure.
        let mut children = HashMap::<&str, Vec<&SessionInfo>>::new();
        use crate::subagents::SubagentsHost;
        for info in s.sessions.iter() {
            if let Some(parent) = info.parent.as_deref()
                && !order.pins.iter().any(|&i| s.sessions[i].id == info.id)
                && info.archived().is_none() && s.editable_child(&info.id)
                && !crate::session_menu::preferences::hidden(server, &info.id) {
                children.entry(parent).or_default().push(info);
            }
        }
        for siblings in children.values_mut() {
            siblings.sort_by_key(|i| (i.created, &i.id));
        }
        let mut pin_rows = Vec::new();
        for info in &pins {
            append(s, info, &children, 0, 0, true, &mut pin_rows);
        }
        let mut sections = Vec::new();
        for (project, rows) in &order.groups {
            let project = project.map(|i| &s.projects[i]);
            let key = format!("project-panel-{}-{}", server.as_str(), project.map_or("other", |p| &p.directory));
            let collapsed = super::folded(s, &key);
            let expanded = s.kernel.slots.try_get(&EXPANDED).is_some_and(|groups| groups.contains(&key));
            let mut drafts = project.and_then(|p| drafts_by_dir.remove(&same_directory_key(&p.directory))).unwrap_or_default();
            let total = rows.len() + drafts.len();
            if collapsed { drafts.clear(); }
            let mut hidden = 0;
            let roots = rows.iter().enumerate().filter_map(|(index, &i)| {
                let info = &s.sessions[i];
                if selected != Some(&info.id) && (collapsed || index >= FIRST) {
                    let (status, _) = s.inbox_status(info);
                    if status == InboxStatus::Ready || (status == InboxStatus::Done && info.outcome_str() == Some("interrupted")) {
                        hidden += 1;
                        if collapsed || !expanded { return None; }
                    }
                }
                Some(info)
            });
            let mut visible = Vec::new();
            let roots: Vec<_> = roots.collect();
            for (index, info) in roots.iter().enumerate() {
                append(s, info, &children, 0, 0, index + 1 == roots.len() && (collapsed || hidden == 0), &mut visible);
            }
            sections.push(Section { drafts, project, key, collapsed, expanded, total, hidden, visible });
        }
        let mut archived: Vec<_> = s.sessions.iter().filter(|i| i.archived().is_some() && i.parent.is_none())
            .chain(s.inbox_archived().iter().filter(|i| s.session(&i.id).is_none())).collect();
        if super::folded(s, "archive") {
            archived.sort_by_key(|i| Reverse(i.archived()));
        }
        Self { unassigned, pins, pin_rows, sections, archived }
    }

    pub(super) fn uids(&self, s: &App) -> Vec<String> {
        let server = crate::servers::runtime::active(s);
        let archive = if super::folded(s, "archive") { self.archived.as_slice() } else { &[] };
        let uid = |info: &&SessionInfo| crate::tabs::session_uid(server, &info.id);
        let mut order: Vec<_> = self.pin_rows.iter().map(|r| uid(&r.info)).collect();
        order.extend(self.unassigned.iter().map(|t| t.uid()));
        for group in &self.sections {
            order.extend(group.drafts.iter().map(|t| t.uid()));
            order.extend(group.visible.iter().map(|row| uid(&row.info)));
        }
        order.extend(archive.iter().map(uid));
        order
    }
}

fn append<'a>(s: &App, info: &'a SessionInfo, children: &HashMap<&str, Vec<&'a SessionInfo>>, depth: usize, guides: u32, last: bool, rows: &mut Vec<SessionRow<'a>>) {
    let descendants = children.get(info.id.as_str()).filter(|_| depth < 32);
    let expanded = descendants.map(|_| super::branch_open(s, &info.id));
    rows.push(SessionRow { info, depth, expanded, count: descendants.map_or(0, Vec::len), guides, last });
    if let Some(children_here) = descendants.filter(|_| expanded == Some(true)) {
        let guides = if last { guides } else { guides | (1 << depth) };
        for (index, child) in children_here.iter().enumerate() {
            append(s, child, children, depth + 1, guides, index + 1 == children_here.len(), rows);
        }
    }
}

/// Checkout candidates follow the same pin order, folds and pagination as the rendered rows.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn visible_checkout_dirs(s: &App) -> HashSet<String> {
    let list = Listing::read(s);
    list.pin_rows.into_iter().map(|r| r.info).chain(list.sections.into_iter().flat_map(|group| group.visible.into_iter().map(|row| row.info)))
        .filter(|info| std::path::Path::new(&info.directory).is_absolute())
        .map(|info| info.directory.clone()).collect()
}

pub(crate) fn visible_uids(s: &App) -> Vec<String> {
    Listing::read(s).uids(s)
}

struct GroupOrder {
    pins: Vec<usize>,
    groups: Vec<(Option<usize>, Vec<usize>)>,
}

impl GroupOrder {
    fn cached(s: &App) -> Rc<Self> {
        // Indices belong to one window and server checkout. Pin preferences and sandbox
        // membership can change outside the tracked cells read while building the groups.
        type Key = (u64, u64, opencode_kit::servers::ServerKey, bool, u64, u64);
        thread_local! {
            static LAST: std::cell::RefCell<Option<(Key, rune::Reads, Rc<GroupOrder>)>> = const { std::cell::RefCell::new(None) };
        }
        let server = crate::servers::runtime::active(s);
        let hidden = crate::servers::registry::is_hidden(s, server);
        let key = (rune::Tracked::id(&s.sessions), rune::Tracked::id(&s.projects), server.clone(), hidden,
            crate::session_menu::preferences::current_generation(), opencode_kit::project::project_sandboxes_version());
        LAST.with_borrow_mut(|cache| {
            if let Some((old, reads, order)) = cache.as_ref()
                && *old == key && !reads.changed() {
                reads.read();
                return order.clone();
            }
            let (order, reads) = rune::tracked_reads(|| Rc::new(Self::build(s, hidden)));
            *cache = Some((key, reads, order.clone()));
            order
        })
    }

    fn build(s: &App, hidden: bool) -> Self {
        let server = crate::servers::runtime::active(s);
        let shown = |info: &SessionInfo| {
            #[cfg(not(target_arch = "wasm32"))]
            if crate::session::agents::native_sessions::ids(s).and_then(|ids| ids.journal(&info.id)).is_some_and(|id| s.session(id).is_some()) {
                return false;
            }
            !hidden && !crate::session_menu::preferences::hidden(server, &info.id)
        };
        let pins: Vec<_> = crate::tabs::pins::state(s).doc.refs()
            .filter(|pin| pin.server == *server)
            .filter_map(|pin| s.session_index(&pin.session_id))
            .filter(|&i| s.sessions[i].archived().is_none() && shown(&s.sessions[i]))
            .collect();
        let pinned: HashSet<_> = pins.iter().copied().collect();
        let mut by_dir = HashMap::<Option<String>, Vec<usize>>::new();
        for (i, info) in s.sessions.iter().enumerate() {
            if info.parent.is_some() || info.archived().is_some() || pinned.contains(&i)
                || crate::view::is_automation(&info.title) || !shown(info) { continue; }
            let dir = s.project_for_session(info).map(|p| same_directory_key(&p.directory));
            by_dir.entry(dir).or_default().push(i);
        }
        // Keep the representative selected by projects.used() and inventory order on ties.
        let used: HashSet<_> = s.used_projects().into_iter().map(|p| (&p.id, &p.directory)).collect();
        let projects = s.projects.iter().enumerate().filter(|(_, p)| used.contains(&(&p.id, &p.directory)));
        let mut groups = Vec::new();
        for project in projects.map(Some).chain(std::iter::once(None)) {
            let dir = project.map(|(_, p)| same_directory_key(&p.directory));
            let mut rows = by_dir.remove(&dir).unwrap_or_default();
            if project.is_none() && rows.is_empty() { continue; }
            rows.sort_by_cached_key(|&i| Reverse(s.recent_page.active_ms(&s.sessions[i])));
            groups.push((project.map(|(i, _)| i), rows));
        }
        groups.sort_by_cached_key(|(_, rows)| Reverse(rows.first().map(|&i| s.recent_page.active_ms(&s.sessions[i]))));
        Self { pins, groups }
    }
}
