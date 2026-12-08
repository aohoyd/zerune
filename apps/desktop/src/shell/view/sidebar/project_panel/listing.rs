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

pub(super) struct Section<'a> {
    pub project: Option<&'a Project>,
    pub key: String,
    pub collapsed: bool,
    pub expanded: bool,
    pub total: usize,
    pub hidden: usize,
    pub visible: Vec<&'a SessionInfo>,
}

pub(super) struct Listing<'a> {
    pub pins: Vec<&'a SessionInfo>,
    pub sections: Vec<Section<'a>>,
    pub archived: Vec<&'a SessionInfo>,
}

impl<'a> Listing<'a> {
    pub(super) fn read(s: &'a App) -> Self {
        let order = GroupOrder::cached(s);
        let pins = order.pins.iter().map(|&i| &s.sessions[i]).collect();
        let server = crate::servers::runtime::active(s);
        let selected = match &*s.route {
            Route::Session { id, server: owner } if owner == server => Some(s.root_of(id)),
            _ => None,
        };
        let mut sections = Vec::new();
        for (project, rows) in &order.groups {
            let project = project.map(|i| &s.projects[i]);
            let key = format!("project-panel-{}-{}", server.as_str(), project.map_or("other", |p| &p.directory));
            let collapsed = s.project_state.customize.collapsed(&key);
            let expanded = s.kernel.slots.try_get(&EXPANDED).is_some_and(|groups| groups.contains(&key));
            let total = rows.len();
            let mut hidden = 0;
            let visible = rows.iter().enumerate().filter_map(|(index, &i)| {
                let info = &s.sessions[i];
                if selected != Some(&info.id) && (collapsed || index >= FIRST) {
                    let (status, _) = s.inbox_status(info);
                    if status == InboxStatus::Ready || (status == InboxStatus::Done && info.outcome.as_deref() == Some("interrupted")) {
                        hidden += 1;
                        if collapsed || !expanded { return None; }
                    }
                }
                Some(info)
            }).collect();
            sections.push(Section { project, key, collapsed, expanded, total, hidden, visible });
        }
        let mut archived: Vec<_> = s.sessions.iter().filter(|i| i.archived.is_some() && i.parent.is_none())
            .chain(s.inbox_archived().iter().filter(|i| s.session(&i.id).is_none())).collect();
        if s.kernel.slots.get(&crate::restore::RESTORE).inbox.archived_expanded {
            archived.sort_by_key(|i| Reverse(i.archived));
        }
        Self { pins, sections, archived }
    }

    pub(super) fn uids(&self, s: &App) -> Vec<String> {
        let server = crate::servers::runtime::active(s);
        let archive = if s.kernel.slots.get(&crate::restore::RESTORE).inbox.archived_expanded { self.archived.as_slice() } else { &[] };
        self.pins.iter().chain(self.sections.iter().flat_map(|group| &group.visible))
            .chain(archive)
            .map(|info| crate::tabs::session_uid(server, &info.id)).collect()
    }
}

/// Checkout candidates follow the same pin order, folds and pagination as the rendered rows.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn visible_checkout_dirs(s: &App) -> HashSet<String> {
    let list = Listing::read(s);
    list.pins.into_iter().chain(list.sections.into_iter().flat_map(|group| group.visible))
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
        type Key = (u32, u32, opencode_kit::servers::ServerKey, bool, u64, u64);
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
        let shown = |info: &SessionInfo| !hidden && !crate::session_menu::preferences::hidden(server, &info.id);
        let pins: Vec<_> = s.project_state.recent.pins.iter()
            .filter_map(|key| super::super::state::split(key))
            .filter(|(owner, _)| *owner == server.as_str())
            .filter_map(|(_, id)| s.session_index(id))
            .filter(|&i| s.sessions[i].archived.is_none() && shown(&s.sessions[i]))
            .collect();
        let pinned: HashSet<_> = pins.iter().copied().collect();
        let mut by_dir = HashMap::<Option<String>, Vec<usize>>::new();
        for (i, info) in s.sessions.iter().enumerate() {
            if info.parent.is_some() || info.archived.is_some() || pinned.contains(&i)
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
