//! Published Review groups use the same handles as other custom diffs. The JS
//! bookmark owns the revision and validates Version() before reusing a handle.
use super::{CUSTOM_DIFFS, CustomDiffEntry, CustomDiffStore};
use crate::{App, Route};
use rune::time::Instant;
use rune_psychoscript::Press;
use std::collections::HashSet;

#[cfg(not(target_arch = "wasm32"))]
const LIMIT: usize = 4 * 1024 * 1024;
#[cfg(target_arch = "wasm32")]
const LIMIT: usize = 512 * 1024;

// A JS handle may outlive its document without ever getting a hide callback.
// The handle owns the immutable group order, so no paths or VM callbacks survive.
pub(super) type Bookmark = std::rc::Rc<std::cell::Cell<Option<Position>>>;

#[derive(Clone, Copy)]
pub(super) struct Position {
    pub file: Option<usize>,
    pub viewed: u64,
    pub offset: Option<f32>,
}

#[derive(Default)]
pub(super) enum State {
    #[default]
    Created,
    Visible(String, Press),
    Suspended(Instant),
}

pub(super) enum Event {
    Bind(String, Press),
    Hide(Instant),
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum EvictionOrder {
    Suspended(Instant),
    Created,
}

impl State {
    pub(super) fn step(&mut self, event: Event) -> bool {
        match event {
            Event::Bind(owner, press) => *self = Self::Visible(owner, press),
            Event::Hide(at) if !matches!(self, Self::Suspended(_)) => {
                *self = Self::Suspended(at);
                return true;
            }
            Event::Hide(_) => {}
        }
        false
    }

    pub(super) fn owner(&self) -> Option<&str> {
        match self {
            Self::Visible(key, _) => Some(key),
            _ => None,
        }
    }

    pub(super) fn press(&self) -> Option<Press> {
        match self {
            Self::Visible(_, press) => Some(press.clone()),
            _ => None,
        }
    }

    pub(super) fn suspended(&self) -> Option<Instant> {
        match self {
            Self::Suspended(at) => Some(*at),
            _ => None,
        }
    }
}

impl CustomDiffEntry {
    pub(super) fn save_bookmark(&self) {
        let Some(mark) = &self.bookmark else { return };
        let doc = &self.review.diffs;
        let mut viewed = 0;
        for (i, file) in doc.files().iter().take(u64::BITS as usize).enumerate() {
            if self.review.file_viewed(file.path()) {
                viewed |= 1 << i;
            }
        }
        mark.set(Some(Position {
            file: self.review.active_path.as_deref().and_then(|p| doc.file_index(p)),
            viewed,
            offset: self.review.display().scroll_offset(),
        }));
    }

    pub(super) fn bytes(&self, seen: &mut HashSet<usize>) -> usize {
        let applied = self
            .applied_props
            .as_ref()
            .and_then(|props| props.2.as_ref());
        self.plugin.capacity()
            + self.bookmark.as_ref().map_or(0, |_| size_of::<Option<Position>>() + 2 * size_of::<usize>())
            + self.navigation.borrow().owner().map_or(0, str::len)
            + self.review.active_path.as_ref().map_or(0, String::capacity)
            + applied.map_or(0, String::capacity)
            + self.collapsed.capacity() * (size_of::<String>() + 1)
            + self.collapsed.iter().map(String::capacity).sum::<usize>()
            + size_of::<crate::review::SessionReview>()
            + self.review.diffs.estimated_bytes_dedup(seen)
            + self.review.git.estimated_bytes(seen)
    }

    pub(super) fn eviction_key(&self) -> Option<(EvictionOrder, u64)> {
        let order = match *self.navigation.borrow() {
            State::Visible(..) => return None,
            State::Suspended(at) => EvictionOrder::Suspended(at),
            State::Created => EvictionOrder::Created,
        };
        Some((order, self.id))
    }
}

impl CustomDiffStore {
    pub(crate) fn suspended_bytes(&self) -> usize {
        let mut seen = HashSet::new();
        self.entries
            .values()
            .filter(|e| e.navigation.borrow().suspended().is_some())
            .map(|e| size_of::<CustomDiffEntry>() + e.bytes(&mut seen))
            .sum()
    }
}

// A draft and the PR page have their own display owners, outside the routed chat.
fn owner(app: &App) -> Option<&str> {
    match rune::Tracked::untracked(&app.route) {
        Route::PullRequests { .. }
            if crate::plugin_host::services::store::request_changes_visible(app) =>
        {
            Some("board")
        }
        Route::Draft(id) => Some(id),
        Route::Session { id, .. } if app.review_surface_visible() => Some(id),
        _ => None,
    }
}

pub(crate) fn trim_review(app: &mut App) {
    let Some(store) = app.kernel.slots.try_untracked(&CUSTOM_DIFFS) else {
        return;
    };
    if !store.entries.values().any(|e| e.plugin == "review") {
        return;
    }
    let visible = owner(app);
    for entry in store.entries.values().filter(|e| e.plugin == "review") {
        let mut state = entry.navigation.borrow_mut();
        if state.owner().is_some() && state.owner() != visible {
            state.step(Event::Hide(Instant::now()));
        }
    }
    trim_suspended(app);
}

pub(super) fn trim_suspended(app: &mut App) {
    loop {
        let store = app.kernel.slots.untracked(&CUSTOM_DIFFS);
        if store.suspended_bytes() <= LIMIT {
            break;
        }
        let Some((_, id)) = store
            .entries
            .values()
            .filter_map(|e| Some((e.navigation.borrow().suspended()?, e.id)))
            .min()
        else {
            break;
        };
        let store = app.kernel.slots.get_mut(&CUSTOM_DIFFS);
        store.entries[&id].save_bookmark();
        store.pressure_releases = store.pressure_releases.saturating_add(1);
        super::close_doc(app, "review", id);
    }
}
