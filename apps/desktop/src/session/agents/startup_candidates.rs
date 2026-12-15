//! Restore tab metadata once and queue one-shot reads when Projects reveals more
//! checkouts. Visible idle rows never acquire long-lived filesystem watches.
use std::{borrow::Cow, collections::HashSet, path::Path};

use opencode_kit::{model::SessionInfo, servers::{ServerKey, TabKey}};
use rune::Tracked;

use super::checkout_tabs::local_tab;
use crate::{App, tabs::Tab, view::sidebar::project_panel::visible_checkout_dirs};

#[derive(Default)]
pub(crate) struct StartupCandidates {
    tabs: Tabs,
    projects: Projects,
}

enum Tabs {
    Initial { missing: HashSet<TabKey> },
    WaitingForInfo { keys: HashSet<TabKey>, stamp: TabStamp },
    Done,
}

impl Default for Tabs {
    fn default() -> Self { Self::Initial { missing: HashSet::new() } }
}

#[derive(PartialEq)]
struct TabStamp((u64, u64), (u64, u64), u64, u64, bool, bool);

impl TabStamp {
    fn read(s: &App) -> Self {
        Self((Tracked::id(&s.tabs), Tracked::version(&s.tabs)),
             (Tracked::id(&s.sessions), Tracked::version(&s.sessions)),
             Tracked::version(s.sidebar_inbox.state_tracked()), s.checkout.home_data_stamp(),
             crate::launch::offline(s), journal_ready(s))
    }
}

#[derive(Default)]
enum Projects {
    #[default]
    Hidden,
    WaitingForList,
    Visible(Box<Visible>),
}

struct Visible {
    server: ServerKey,
    preferences: u64,
    sandboxes: u64,
    reads: rune::Reads,
    dirs: HashSet<String>,
}

enum ProjectEvent {
    Hide,
    WaitForList,
    Listed(Box<Visible>),
}

impl Projects {
    fn step(&mut self, event: ProjectEvent, queue: &mut HashSet<String>) {
        *self = match event {
            ProjectEvent::Hide => Self::Hidden,
            ProjectEvent::WaitForList => Self::WaitingForList,
            ProjectEvent::Listed(next) => {
                match self {
                    Self::Visible(old) if old.server == next.server => {
                        queue.extend(next.dirs.difference(&old.dirs).cloned());
                    }
                    _ => queue.extend(next.dirs.iter().cloned()),
                }
                Self::Visible(next)
            }
        };
    }

    fn poll(&mut self, s: &App, queue: &mut HashSet<String>) {
        if !visible_projects(s) {
            if !matches!(self, Self::Hidden) { self.step(ProjectEvent::Hide, queue); }
            return;
        }
        let server = crate::servers::runtime::active(s);
        let preferences = crate::session_menu::preferences::current_generation();
        let sandboxes = opencode_kit::project::project_sandboxes_version();
        if let Self::Visible(old) = self
            && old.server == *server && old.preferences == preferences
            && old.sandboxes == sandboxes && !old.reads.changed()
        {
            return;
        }
        // Local rows arrive independently of the server's first session page.
        let agents = s.kernel.slots.get(&super::STATE);
        let journal_pending = super::local(s) && matches!(agents.link, super::Link::Online(_))
            && !matches!(agents.catch_up, super::history::CatchUp::Live);
        let listed = !matches!(s.recent_reload, crate::recent_page::Reload::BeforeFirstPage);
        if journal_pending || (!listed && !crate::launch::offline(s)) {
            self.step(ProjectEvent::WaitForList, queue);
            return;
        }
        // Capture the same row dependencies as the rendered listing, including
        // disclosure, pins, paging and route-driven expansion of child chats.
        let (dirs, reads) = rune::tracked_reads(|| visible_checkout_dirs(s));
        self.step(ProjectEvent::Listed(Box::new(Visible {
            server: server.clone(), preferences, sandboxes, reads, dirs,
        })), queue);
    }
}

fn visible_projects(s: &App) -> bool {
    !s.window.is_settings() && s.shows_sidebar()
        && (*s.sidebar_open || s.peek_state().shown())
        && s.nav_surface() == crate::tabs::actions::NavSurface::ProjectPanel
        && local_tab(s, crate::servers::runtime::active(s))
}

fn journal_ready(s: &App) -> bool {
    if !super::local(s) { return false; }
    matches!(s.kernel.slots.get(&super::STATE).catch_up, super::history::CatchUp::Live)
}

enum TabDirectory<'a> {
    Resolved(Cow<'a, str>),
    WaitingForInfo,
    Unavailable,
}

fn session_directory<'a>(info: &SessionInfo, path: Cow<'a, str>, saved: &'a str) -> TabDirectory<'a> {
    if info.archived().is_some() { return TabDirectory::Unavailable; }
    if Path::new(&path[..]).is_absolute() { return TabDirectory::Resolved(path); }
    if Path::new(saved).is_absolute() { return TabDirectory::Resolved(saved.into()); }
    TabDirectory::Unavailable
}

fn directory<'a>(s: &'a App, tab: &'a Tab) -> TabDirectory<'a> {
    if tab.is_draft() || !local_tab(s, &tab.server)
        || s.sidebar_inbox.archives.get(&tab.server).is_some_and(|a| a.list.iter().any(|i| i.id == tab.id))
    {
        return TabDirectory::Unavailable;
    }
    let saved = tab.directory.as_str();
    let active = &tab.server == crate::servers::runtime::active(s);
    if active {
        if let Some(info) = s.session(&tab.id) {
            return session_directory(info, info.directory.as_str().into(), saved);
        }
    } else {
        if let Some(dir) = crate::servers::runtime::with_parked_session_data(s, &tab.server, |rows, _| {
            rows.iter().find(|info| info.id == tab.id)
                .map(|info| session_directory(info, Cow::Owned(info.directory.clone()), saved))
        }).flatten() { return dir; }
        if let Some(info) = s.saved_inbox_session(&tab.server, &tab.id)
        {
            return session_directory(info, info.directory.as_str().into(), saved);
        }
    }
    if Path::new(saved).is_absolute() { return TabDirectory::Resolved(saved.into()); }
    if s.launch.phase(tab.server.as_str()).is_some_and(|phase| phase.offline())
        || active && super::managed(&tab.id) && journal_ready(s)
    {
        return TabDirectory::Unavailable;
    }
    TabDirectory::WaitingForInfo
}

/// Resolve the same owner and path for subscribing, rendering, and retaining the cached label.
pub(crate) fn tab_directory<'a>(s: &'a App, tab: &'a Tab) -> Option<Cow<'a, str>> {
    match directory(s, tab) {
        TabDirectory::Resolved(dir) => Some(dir),
        _ => None,
    }
}

pub(crate) fn relevant_dirs(s: &App) -> HashSet<String> {
    let mut dirs = if visible_projects(s) { visible_checkout_dirs(s) } else { HashSet::new() };
    dirs.extend(s.tabs.iter().filter_map(|tab| tab_directory(s, tab)).map(Cow::into_owned));
    dirs
}

impl StartupCandidates {
    pub(crate) fn missing_info(&mut self, tab: TabKey) {
        match &mut self.tabs {
            Tabs::Initial { missing } => { missing.insert(tab); }
            Tabs::WaitingForInfo { keys, .. } => {
                keys.remove(&tab);
                if keys.is_empty() { self.tabs = Tabs::Done; }
            }
            Tabs::Done => {}
        }
    }

    pub(crate) fn finished(&self) -> bool {
        matches!(self.tabs, Tabs::Done) && !matches!(self.projects, Projects::WaitingForList)
    }

    pub(crate) fn poll(&mut self, s: &App) -> HashSet<String> {
        let mut dirs = HashSet::new();
        if s.window.is_settings() {
            self.tabs = Tabs::Done;
            self.projects.step(ProjectEvent::Hide, &mut dirs);
            return dirs;
        }

        match &self.tabs {
            Tabs::Done => {}
            // A fresh profile can import the Beta tabs along with the first server response.
            Tabs::Initial { .. } if s.tabs.is_empty() && s.window.fresh && crate::launch::waiting(s) => {}
            Tabs::WaitingForInfo { stamp, .. } if stamp == &TabStamp::read(s) => {}
            stage => {
                let mut missing = HashSet::new();
                for tab in s.tabs.iter() {
                    if matches!(stage, Tabs::WaitingForInfo { keys, .. } if !keys.contains(&tab.key()))
                        || matches!(stage, Tabs::Initial { missing } if missing.contains(&tab.key()))
                    { continue; }
                    match directory(s, tab) {
                        TabDirectory::Resolved(dir) => { dirs.insert(dir.into_owned()); }
                        TabDirectory::WaitingForInfo => { missing.insert(tab.key()); }
                        TabDirectory::Unavailable => {}
                    }
                }
                self.tabs = if missing.is_empty() { Tabs::Done }
                    else { Tabs::WaitingForInfo { keys: missing, stamp: TabStamp::read(s) } };
            }
        }

        self.projects.poll(s, &mut dirs);
        dirs
    }
}
