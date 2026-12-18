//! Keep a session's tree, diff and reading projection together while its tab is hidden.
//! Load and Latest still own request status and cancellation tickets.
use crate::{
    ChangeMode, ReviewPane, SessionReview,
    branch::Target,
    data::ReviewFetchScope,
    reclaim::{cache_entry_bytes, session_extra_bytes},
};
use std::collections::HashSet;

// The other half of the inactive allowance belongs to hosted reviews and plugins.
#[cfg(not(target_arch = "wasm32"))]
const LIMIT: usize = 8 * 1024 * 1024;
#[cfg(target_arch = "wasm32")]
const LIMIT: usize = 1024 * 1024;

// The session id is the key in ReviewPane.sessions. Revisions invalidate content,
// whereas a change of checkout or comparison invalidates the owner itself.
#[derive(PartialEq, Eq)]
pub(crate) struct Owner {
    pub server: Box<str>,
    pub directory: Box<str>,
    pub mode: ChangeMode,
    pub target: Target,
}

impl Owner {
    pub(crate) fn current(host: &dyn crate::ReviewHost, sid: &str, directory: &str) -> Self {
        let mode = host
            .review()
            .sessions
            .get(sid)
            .map_or(ChangeMode::Git, |sr| sr.mode);
        Self {
            server: host.live_server().map_or("", |s| s.base.as_str()).into(),
            directory: crate::dir_key(directory).into_boxed_str(),
            mode,
            target: crate::branch::selected(host, sid, mode),
        }
    }
}

pub(crate) struct Document {
    owner: Owner,
    offset: Option<f32>,
}

#[derive(Default)]
pub(crate) enum State {
    #[default]
    Released,
    Summary(Box<Document>),
    Loading(Box<Document>),
    Visible(Box<Document>),
    Suspended(Box<Document>),
}

enum Event {
    Open(Box<Document>),
    Hide,
    Resume,
    Landed,
    OwnerChanged,
    Pressure(Option<f32>),
    Restore,
    Close,
}

enum Effect {
    None,
    Cancel,
    Discard,
    Release,
    Restore(f32),
}

impl State {
    fn owner(&self) -> Option<&Owner> {
        match self {
            Self::Released => None,
            Self::Summary(owner)
            | Self::Loading(owner)
            | Self::Visible(owner)
            | Self::Suspended(owner) => Some(&owner.owner),
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        self.owner().map_or(0, |owner| {
            size_of::<Document>()
                + owner.server.len()
                + owner.directory.len()
                + match &owner.target {
                    Target::Checkout(Some(base)) => base.capacity(),
                    _ => 0,
                }
        })
    }

    pub(crate) fn foreground(&self) -> bool {
        matches!(self, Self::Loading(_) | Self::Visible(_))
    }
}

fn step(state: &mut State, event: Event) -> Effect {
    use State::*;
    match (std::mem::take(state), event) {
        (_, Event::OwnerChanged) => return Effect::Discard,
        (_, Event::Close) => return Effect::Release,
        (
            Visible(mut doc) | Suspended(mut doc) | Loading(mut doc) | Summary(mut doc),
            Event::Pressure(offset),
        ) => {
            doc.offset = offset.or(doc.offset);
            *state = Summary(doc);
            return Effect::Release;
        }
        (Visible(mut doc), Event::Restore) => {
            let offset = doc.offset.take();
            *state = Visible(doc);
            return offset.map_or(Effect::None, Effect::Restore);
        }
        (Released, Event::Pressure(_)) => return Effect::Release,
        (Released, Event::Open(doc)) => *state = Summary(doc),
        (Summary(owner), Event::Resume) => *state = Loading(owner),
        (Summary(owner), Event::Landed) => *state = Suspended(owner),
        (Loading(owner), Event::Hide) => {
            *state = Summary(owner);
            return Effect::Cancel;
        }
        (Visible(owner), Event::Hide) => {
            *state = Suspended(owner);
            return Effect::Cancel;
        }
        (Suspended(owner), Event::Resume) | (Loading(owner), Event::Landed) => {
            *state = Visible(owner)
        }
        (previous, _) => *state = previous,
    }
    Effect::None
}

impl SessionReview {
    pub fn has_restore_offset(&self) -> bool {
        self.payloads.is_full()
            && matches!(&self.retention, State::Visible(doc) if doc.offset.is_some())
    }

    pub fn take_restore_offset(&mut self) -> Option<f32> {
        if self.has_restore_offset()
            && let Effect::Restore(y) = step(&mut self.retention, Event::Restore)
        {
            return Some(y);
        }
        None
    }

    pub(crate) fn resume_document(&mut self, scope: ReviewFetchScope) {
        if scope == ReviewFetchScope::Full {
            step(&mut self.retention, Event::Resume);
            if self.payloads.is_full() {
                self.document_ready();
            }
        }
    }

    pub(crate) fn document_ready(&mut self) {
        step(&mut self.retention, Event::Landed);
    }

    pub(crate) fn discard_document(&mut self) {
        if let Effect::Discard = step(&mut self.retention, Event::OwnerChanged) {
            self.generation = self.generation.wrapping_add(1);
            self.clear_for_mode_switch();
        }
    }

    pub(crate) fn close_document(&mut self) {
        if let Effect::Release = step(&mut self.retention, Event::Close) {
            self.release_heavy_diffs();
        }
    }
}

impl ReviewPane {
    pub(crate) fn bind_owner(&mut self, sid: &str, owner: Owner) {
        let sr = self.sessions.entry(sid.to_owned()).or_default();
        if let Some(previous) = sr.retention.owner() {
            if previous == &owner {
                return;
            }
            sr.discard_document();
        }
        step(
            &mut sr.retention,
            Event::Open(Box::new(Document {
                owner,
                offset: None,
            })),
        );
        self.clear_asked_for(sid);
    }

    /// Called only on a visibility or route change. Keep other mounted plugin views pinned.
    pub fn needs_suspend(&self, next: Option<&str>, visible: &[String]) -> bool {
        self.sessions.iter().any(|(id, sr)| {
            sr.retention.foreground() && next != Some(id.as_str()) && !visible.contains(id)
        })
    }

    pub fn suspend_except(&mut self, next: Option<&str>, visible: &[String]) {
        for (id, sr) in &mut self.sessions {
            if next == Some(id.as_str()) || visible.contains(id) {
                continue;
            }
            if let Effect::Cancel = step(&mut sr.retention, Event::Hide)
                && self.file_fetch_session.as_ref() == Some(id)
            {
                self.file_fetch.cancel();
                self.file_fetch_session = None;
                sr.git.context_scan.set(Default::default());
            }
        }
        if let Some((id, _, _, ReviewFetchScope::Full)) = &self.asked
            && next != Some(id.as_str())
            && !visible.contains(id)
        {
            self.clear_asked();
        }
        self.trim_suspended(&|id| next == Some(id) || visible.iter().any(|v| v == id));
    }

    fn inactive_bytes(&self, pinned: &dyn Fn(&str) -> bool) -> usize {
        let mut seen = HashSet::new();
        let docs = self
            .sessions
            .iter()
            .filter(|(id, _)| !pinned(id))
            .fold(0usize, |n, (id, sr)| {
                n.saturating_add(session_extra_bytes(id.capacity(), sr, &mut seen))
            });
        self.cache.iter().fold(docs, |n, (key, entry)| {
            n.saturating_add(cache_entry_bytes(key, entry, &mut seen))
        })
    }

    pub(crate) fn over_budget(&self, pinned: &dyn Fn(&str) -> bool) -> bool {
        self.inactive_bytes(pinned) > LIMIT
    }

    pub fn suspended_bytes(&self) -> usize {
        self.inactive_bytes(&|id| self.sessions[id].retention.foreground())
    }

    pub(crate) fn trim_suspended(&mut self, pinned: &dyn Fn(&str) -> bool) {
        while self.over_budget(pinned) {
            // A directory snapshot is reproducible and may share its buffers with a session.
            if let Some(key) = self
                .cache
                .iter()
                .min_by_key(|(_, entry)| entry.seq)
                .map(|(key, _)| key.clone())
            {
                if let Some(entry) = self.cache.remove(&key) {
                    entry.drop_heavy_off_ui();
                }
                continue;
            }
            let Some((_, sr)) = self
                .sessions
                .iter_mut()
                .filter(|(id, sr)| {
                    !pinned(id)
                        && (sr.has_heavy_diffs() || !sr.meta.is_empty() || !sr.folders.is_empty())
                })
                .min_by_key(|(_, sr)| sr.last_used)
            else {
                break;
            };
            let offset = sr.display().scroll_offset();
            if let Effect::Release = step(&mut sr.retention, Event::Pressure(offset)) {
                if sr.has_heavy_diffs() {
                    self.pressure_releases = self.pressure_releases.saturating_add(1);
                    sr.release_heavy_diffs();
                } else {
                    // A very large tree can exceed the allowance even without hunks.
                    let path = sr.active_path.take();
                    sr.clear_for_mode_switch();
                    sr.active_path = path;
                }
            }
        }
    }
}
