//! Shared visible order for rendering and keyboard navigation. Official's
//! packages/app/src/shell/titlebar/recent-sessions.tsx numbers rows after the visible pins.
use super::{EXPANDED, FIRST};
use crate::{App, Route};
use crate::inbox_model::InboxStatus;
use opencode_kit::model::{Project, SessionInfo};
use opencode_servers::home::same_directory_key;
use std::cmp::Reverse;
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
        let (pins, sessions) = sessions(s);
        let mut groups = HashMap::<Option<String>, Vec<&SessionInfo>>::new();
        for session in sessions {
            let dir = s.project_for_session(session).map(|p| same_directory_key(&p.directory));
            groups.entry(dir).or_default().push(session);
        }
        // Keep the representative selected by projects.used() (runtime/server/runtime.tsx)
        // and inventory order on ties. Different project IDs may name the same checkout.
        let used: HashSet<_> = s.used_projects().into_iter().map(|p| (&p.id, &p.directory)).collect();
        let projects = s.projects.iter().filter(|p| used.contains(&(&p.id, &p.directory)));
        let server = crate::servers::runtime::active(s);
        let selected = match &*s.route {
            Route::Session { id, server: owner } if owner == server => Some(s.root_of(id)),
            _ => None,
        };
        let mut sections = Vec::new();
        for project in projects.map(Some).chain(std::iter::once(None)) {
            let mut rows = groups.remove(&project.map(|p| same_directory_key(&p.directory))).unwrap_or_default();
            if project.is_none() && rows.is_empty() { continue; }
            rows.sort_by_cached_key(|info| Reverse(s.recent_page.active_ms(info)));
            let active = rows.first().map(|info| s.recent_page.active_ms(info));
            let key = format!("project-panel-{}-{}", server.as_str(), project.map_or("other", |p| &p.directory));
            let collapsed = s.project_state.customize.collapsed(&key);
            let expanded = s.kernel.slots.try_get(&EXPANDED).is_some_and(|groups| groups.contains(&key));
            let total = rows.len();
            let mut hidden = 0;
            let visible = rows.into_iter().enumerate().filter_map(|(index, info)| {
                if selected != Some(&info.id) && (collapsed || index >= FIRST) {
                    let (status, _) = s.inbox_status(info);
                    if status == InboxStatus::Ready || (status == InboxStatus::Done && info.outcome.as_deref() == Some("interrupted")) {
                        hidden += 1;
                        if collapsed || !expanded { return None; }
                    }
                }
                Some(info)
            }).collect();
            sections.push((Reverse(active), Section { project, key, collapsed, expanded, total, hidden, visible }));
        }
        sections.sort_by_key(|(active, _)| *active);
        let mut archived: Vec<_> = s.sessions.iter().filter(|i| i.archived.is_some() && i.parent.is_none())
            .chain(s.inbox_archived().iter().filter(|i| s.session(&i.id).is_none())).collect();
        if s.kernel.slots.get(&crate::restore::RESTORE).inbox.archived_expanded {
            archived.sort_by_key(|i| Reverse(i.archived));
        }
        Self { pins, sections: sections.into_iter().map(|(_, section)| section).collect(), archived }
    }

    pub(super) fn uids(&self, s: &App) -> Vec<String> {
        let server = crate::servers::runtime::active(s);
        let archive = if s.kernel.slots.get(&crate::restore::RESTORE).inbox.archived_expanded { self.archived.as_slice() } else { &[] };
        self.pins.iter().chain(self.sections.iter().flat_map(|group| &group.visible))
            .chain(archive)
            .map(|info| crate::tabs::session_uid(server, &info.id)).collect()
    }
}

pub(crate) fn visible_uids(s: &App) -> Vec<String> {
    Listing::read(s).uids(s)
}

fn sessions(s: &App) -> (Vec<&SessionInfo>, Vec<&SessionInfo>) {
    let here = crate::servers::runtime::active(s);
    if crate::servers::registry::is_hidden(s, here) {
        return (Vec::new(), Vec::new());
    }
    let st = &s.project_state.recent;
    let shown = |i: &&SessionInfo| !crate::session_menu::preferences::hidden(here, &i.id);
    let pinned: Vec<&SessionInfo> = st
        .pins
        .iter()
        .filter_map(|k| super::super::state::split(k))
        .filter(|(server, _)| *server == here.as_str())
        .filter_map(|(_, id)| s.session(id))
        .filter(|i| i.archived.is_none())
        .filter(shown)
        .collect();
    let recent: Vec<&SessionInfo> = s
        .sessions
        .iter()
        .filter(|i| i.parent.is_none() && i.archived.is_none() && !crate::view::is_automation(&i.title) && !pinned.iter().any(|p| p.id == i.id))
        .filter(shown)
        .collect();
    (pinned, recent)
}
