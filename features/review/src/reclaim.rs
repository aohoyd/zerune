//! Maintenance and heap accounting for Review sessions and their shared directory snapshots.

use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::rc::Rc;
use std::sync::Arc;

use opencode_code_view::DiffDocState;
use opencode_code_view::data::review::ReviewFileMeta;
use opencode_code_view::prepared::drop_off_ui;
use rune_kit::{FileNode, TreeModel};

use crate::{
    CachedReview, CachedVcs, ChangeMode, DiffPayloadsEvent, REVIEW_CACHE_CAP, REVIEW_CACHE_MAX_BYTES,
    REVIEW_CACHE_MAX_LINES, REVIEW_SESSIONS_CAP, ReviewCacheKey,
    ReviewPane, SessionReview, dir_key, folders::Listing, meta_lines,
};

/// Active routing and visible-surface context for one [`ReviewPane`] maintenance sweep.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReviewSweepContext<'a> {
    pub active_session: Option<&'a str>,
    pub active_dir: Option<&'a str>,
    pub active_server: Option<&'a str>,
    /// Distinct session IDs rendered by currently visible plugin `ui.diffView` surfaces.
    pub visible_sessions: &'a [&'a str],
}

/// Explicit trim policy for one [`ReviewPane`] sweep pass, eliminating illegal boolean pairings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewSweepMode {
    /// Review, narrow Changes, or a mounted `ui.diffView` is visible: keep active diffs hot.
    Shown,
    /// Review surfaces are closed, but active diffs stay pinned (cooling window or offline/fixture).
    ClosedPinned,
    /// Count the hidden active session against the inactive allowance and
    /// cap `cache` to at most one compact snapshot (`<= 512 KiB`).
    ClosedRelease,
}

impl ReviewSweepMode {
    #[inline]
    pub fn is_shown(self) -> bool {
        matches!(self, Self::Shown)
    }

    #[inline]
    pub fn releases_active(self) -> bool {
        matches!(self, Self::ClosedRelease)
    }
}

/// Shared immutable `Arc<[T]>` slice shared between `SessionReview` and `CachedReview` without
/// deep cloning while staying `Send + 'static` for `drop_off_ui`.
#[derive(Debug, PartialEq, Eq)]
pub struct SharedSlice<T>(Arc<[T]>);

impl<T> Clone for SharedSlice<T> {
    fn clone(&self) -> Self { Self(Arc::clone(&self.0)) }
}

impl<T> Default for SharedSlice<T> {
    fn default() -> Self { Self(Arc::from([])) }
}

impl<T> Deref for SharedSlice<T> {
    type Target = [T];
    fn deref(&self) -> &[T] { &self.0 }
}

impl<T> AsRef<[T]> for SharedSlice<T> {
    fn as_ref(&self) -> &[T] { &self.0 }
}

impl<T> From<Vec<T>> for SharedSlice<T> {
    fn from(v: Vec<T>) -> Self { Self(Arc::from(v)) }
}

impl<T: Clone> Extend<T> for SharedSlice<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        let mut v = self.0.to_vec();
        v.extend(iter);
        self.0 = Arc::from(v);
    }
}

impl<'a, T> IntoIterator for &'a SharedSlice<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter { self.0.iter() }
}

impl<T> SharedSlice<T> {
    /// Allocation length for heap accounting compatibility with slice/vec callers.
    pub fn capacity(&self) -> usize { self.0.len() }
}

/// Maximum `CachedReview` snapshots kept across quiet maintenance when Review is visible.
const MAINTENANCE_CACHE_SHOWN_CAP: usize = 1;
/// Maximum `CachedReview` snapshots kept across quiet maintenance when Review is closed.
const MAINTENANCE_CACHE_CLOSED_CAP: usize = 1;
/// Maximum total entry size (`512 KiB`, including `files`, `meta`, `listed`, and `folders`) of the
/// single warm `CachedReview` snapshot retained for instant reopen under `ClosedRelease`.
const CLOSED_CACHE_MAX_BYTES: usize = 512 * 1024;

impl SessionReview {
    pub(crate) fn has_heavy_diffs(&self) -> bool {
        self.git.continuous() || self.git.anchors.is_some() || !self.diffs.files().is_empty()
            || self.diffs.full_text_bytes() > 0
            || self.narrow.has_heavy_diffs()
    }

    /// Releases heavy `DiffDocState` and narrow diff buffers off the UI thread while preserving
    /// lightweight summary metadata (`meta`, `listed`, `tree`, `folders`, `root_count`) and
    /// navigation state (`active_path`, `narrow.open_paths()`, `mode`, `find_query`). Transitions
    /// `DiffPayloads::Full -> DiffPayloads::SummaryOnly` without resetting `Load::Ready`, so
    /// `Diff.Summary` and `Diff.Files` stay `"ready"` with zero `"loading"` flicker and zero
    /// refetch churn while Review is closed.
    pub(crate) fn release_heavy_diffs(&mut self) -> bool {
        if !self.has_heavy_diffs() {
            return false;
        }
        self.git.release();
        let mut fresh = DiffDocState::default();
        fresh.carry_find_from(&self.diffs);
        let old_diffs = std::mem::replace(&mut self.diffs, fresh);
        if !old_diffs.files().is_empty() || old_diffs.full_text_bytes() > 0 {
            drop_off_ui(old_diffs.into_send_drop());
        }
        let _ = self.narrow.release_heavy_diffs();
        self.payloads.step(DiffPayloadsEvent::ReleaseHeavy);
        self.stamp += 1;
        true
    }
}

impl ReviewPane {
    /// Whether any session in [`ReviewPane`] currently retains loaded heavy diff hunks.
    pub fn has_heavy_diffs(&self) -> bool {
        self.sessions.values().any(SessionReview::has_heavy_diffs)
    }

    pub fn has_closed_session_prunable(&self, id: &str, ctx: ReviewSweepContext<'_>) -> bool {
        !ctx.visible_sessions.contains(&id) && self.sessions.contains_key(id)
    }

    /// An explicit close forgets this view. Shared directory snapshots have separate owners.
    pub fn release_closed_session(&mut self, id: &str, ctx: ReviewSweepContext<'_>) -> bool {
        if !self.has_closed_session_prunable(id, ctx) { return false; }
        if let Some(sr) = self.sessions.get_mut(id) {
            sr.close_document();
        }
        self.remove_session(id);
        let keys: Vec<_> = self.cache.keys().filter(|key| {
            matches!(key, ReviewCacheKey::Turn { session_id, .. } if session_id == id)
        }).cloned().collect();
        for key in keys {
            if let Some(entry) = self.cache.remove(&key) { entry.drop_heavy_off_ui(); }
        }
        true
    }

    /// Fast O(1) check whether any sessions, diff snapshots, VCS cache, or `waiting` entries exist.
    pub fn has_retained_state(&self) -> bool {
        !self.sessions.is_empty()
            || !self.cache.is_empty()
            || !self.vcs_cache.is_empty()
            || !self.waiting.is_empty()
    }

    /// Monotonic `(session_seq, cache_seq)` stamp bumped on diff loads and cache updates,
    /// unaffected by reclaim trims so closed-panel cooling detects reopen/reload activity.
    pub fn activity_seq(&self) -> (u64, u64) {
        (self.session_seq, self.cache_seq)
    }

    /// Whether a live diff fetch is currently in flight.
    pub fn diff_fetch_pending(&self) -> bool {
        self.diff_fetch.is_pending()
    }

    /// Avoid the cross-server walk when all hidden documents fit.
    pub fn has_active_closed_prunable(
        &self,
        ctx: ReviewSweepContext<'_>,
        mode: ReviewSweepMode,
    ) -> bool {
        self.waiting.iter().any(|sid| !self.sessions.contains_key(sid))
            || self.has_extra_cache(ctx, mode)
            || self.over_budget(&|id| self.is_heavy_pinned(id, ctx, mode))
    }

    /// Whether session `id` has in-flight diff, file-text, listing, or folder work.
    fn is_session_in_flight(&self, id: &str) -> bool {
        let asked_id = self
            .diff_fetch
            .is_pending()
            .then_some(self.asked.as_ref().map(|(sid, ..)| sid.as_str()))
            .flatten();
        let file_fetch_id = self
            .file_fetch
            .is_pending()
            .then_some(self.file_fetch_session.as_deref())
            .flatten();
        let folder_loading = self
            .sessions
            .get(id)
            .is_some_and(|sr| sr.folders.values().any(|l| matches!(l, Listing::Loading(_))));
        asked_id == Some(id)
            || file_fetch_id == Some(id)
            || self.waiting.contains(id)
            || folder_loading
    }

    /// Whether session `id` is pinned against full session removal (active routing, visible
    /// plugin `ui.diffView`, or in-flight work).
    fn is_session_pinned(&self, id: &str, ctx: ReviewSweepContext<'_>) -> bool {
        ctx.active_session == Some(id)
            || ctx.visible_sessions.contains(&id)
            || self.is_session_in_flight(id)
    }

    /// Whether session `id` is pinned against heavy-diff / `full_texts` release.
    fn is_heavy_pinned(&self, id: &str, mut ctx: ReviewSweepContext<'_>, mode: ReviewSweepMode) -> bool {
        if mode.releases_active() {
            ctx.active_session = None;
        }
        self.is_session_pinned(id, ctx)
    }

    fn active_files_ptr(&self, active_session: Option<&str>) -> Option<usize> {
        active_session
            .and_then(|sid| self.sessions.get(sid))
            .filter(|sr| !sr.diffs.files().is_empty())
            .map(|sr| sr.diffs.files_ptr())
    }

    fn active_mode(&self, active_session: Option<&str>) -> Option<ChangeMode> {
        active_session
            .and_then(|sid| self.sessions.get(sid))
            .map(|sr| sr.mode)
    }

    /// Selects at most one active cache snapshot to retain while Review is shown or closed-pinned:
    /// prefers the entry sharing the active session's live `Rc<Vec<FileDiff>>`, then an exact match
    /// on `(active_server, active_session / active_dir, active_mode)`, breaking ties by recency.
    fn pick_shown_cache_keeper(
        &self,
        ctx: ReviewSweepContext<'_>,
        active_dir_key: Option<&str>,
        active_mode: Option<ChangeMode>,
        active_files_ptr: Option<usize>,
    ) -> Option<ReviewCacheKey> {
        let server_matches = |sb: &str| ctx.active_server.is_none_or(|act| act == sb);
        let tier = |k: &ReviewCacheKey, entry: &CachedReview| -> u8 {
            if !entry.files.is_empty() && active_files_ptr == Some(Rc::as_ptr(&entry.files).addr()) {
                return 3;
            }
            match (active_mode, k) {
                (Some(ChangeMode::Turn), ReviewCacheKey::Turn { server_base, session_id })
                    if server_matches(server_base) && ctx.active_session == Some(session_id.as_str()) => 2,
                (Some(mode), ReviewCacheKey::Vcs { server_base, directory, mode: cm })
                    if server_matches(server_base) && mode == *cm && active_dir_key == Some(directory.as_str()) => 2,
                (None, ReviewCacheKey::Turn { server_base, session_id })
                    if server_matches(server_base) && ctx.active_session == Some(session_id.as_str()) => 1,
                (None, ReviewCacheKey::Vcs { server_base, directory, .. })
                    if server_matches(server_base) && active_dir_key == Some(directory.as_str()) => 1,
                _ => 0,
            }
        };
        self.cache
            .iter()
            .filter_map(|(k, v)| {
                let t = tier(k, v);
                (t > 0).then_some((t, v.seq, k))
            })
            .max_by_key(|&(t, seq, _)| (t, seq))
            .map(|(_, _, k)| k.clone())
    }

    fn has_extra_cache(&self, ctx: ReviewSweepContext<'_>, mode: ReviewSweepMode) -> bool {
        if mode.releases_active() {
            return self.cache.len() > MAINTENANCE_CACHE_CLOSED_CAP
                || self.cache.values().any(|v| cache_entry_total_bytes(v) > CLOSED_CACHE_MAX_BYTES);
        }
        let cache_cap = MAINTENANCE_CACHE_SHOWN_CAP;
        if self.cache.len() <= cache_cap {
            return false;
        }
        let active_dir_key = ctx.active_dir.filter(|d| !d.is_empty()).map(dir_key);
        let active_mode = self.active_mode(ctx.active_session);
        let active_ptr = self.active_files_ptr(ctx.active_session);
        let keeper = self.pick_shown_cache_keeper(ctx, active_dir_key.as_deref(), active_mode, active_ptr);
        self.cache.keys().any(|k| keeper.as_ref() != Some(k))
    }

    /// Selects the single best compact cache snapshot to retain while Review is closed, preferring
    /// the active server and current change mode, then any active-session/directory entry, then LRU.
    fn pick_closed_cache_keeper(
        &self,
        ctx: ReviewSweepContext<'_>,
        active_dir_key: Option<&str>,
    ) -> Option<ReviewCacheKey> {
        let active_mode = self.active_mode(ctx.active_session);
        let server_matches = |sb: &str| ctx.active_server.is_none_or(|act| act == sb);
        let tier = |k: &ReviewCacheKey| -> u8 {
            match (active_mode, k) {
                (Some(ChangeMode::Turn), ReviewCacheKey::Turn { server_base, session_id })
                    if server_matches(server_base) && ctx.active_session == Some(session_id.as_str()) => 2,
                (Some(mode), ReviewCacheKey::Vcs { server_base, directory, mode: cm })
                    if server_matches(server_base) && mode == *cm && active_dir_key == Some(directory.as_str()) => 2,
                (_, ReviewCacheKey::Turn { server_base, session_id })
                    if server_matches(server_base) && ctx.active_session == Some(session_id.as_str()) => 1,
                (_, ReviewCacheKey::Vcs { server_base, directory, .. })
                    if server_matches(server_base) && active_dir_key == Some(directory.as_str()) => 1,
                _ => 0,
            }
        };
        self.cache
            .iter()
            .filter(|(_, v)| cache_entry_total_bytes(v) <= CLOSED_CACHE_MAX_BYTES)
            .max_by_key(|(k, v)| (tier(k), v.seq))
            .map(|(k, _)| k.clone())
    }

    /// Untracked pre-check for [`Self::trim_maintenance`] so clean windows skip mutating `REVIEW`.
    pub fn has_prunable_maintenance(
        &self,
        kept_ids: &HashSet<&str>,
        ctx: ReviewSweepContext<'_>,
        mode: ReviewSweepMode,
    ) -> bool {
        let closed_removable = self
            .sessions
            .keys()
            .any(|id| !kept_ids.contains(id.as_str()) && !self.is_session_pinned(id, ctx));
        self.contexts.cold(ctx, mode) || closed_removable || self.has_extra_cache(ctx, mode)
            || self.over_budget(&|id| self.is_heavy_pinned(id, ctx, mode))
    }

    /// Keep a complete review through both active and idle cleanup, under the same byte cap.
    pub fn trim_maintenance(
        &mut self,
        kept_ids: &HashSet<&str>,
        ctx: ReviewSweepContext<'_>,
        mode: ReviewSweepMode,
    ) {
        if self.contexts.cold(ctx, mode) { self.contexts.clear(); }
        let cache_cap = if mode.is_shown() { MAINTENANCE_CACHE_SHOWN_CAP } else { MAINTENANCE_CACHE_CLOSED_CAP };
        let closed: Vec<String> = self
            .sessions
            .keys()
            .filter(|id| !kept_ids.contains(id.as_str()) && !self.is_session_pinned(id, ctx))
            .cloned()
            .collect();
        for id in closed {
            self.clear_asked_for(&id);
            if let Some(evicted) = self.sessions.remove(&id) {
                evicted.drop_heavy_off_ui();
            }
        }
        let active_dir_key = ctx.active_dir.filter(|d| !d.is_empty()).map(dir_key);
        if mode.releases_active() {
            let mut drop_keys: Vec<ReviewCacheKey> = self
                .cache
                .iter()
                .filter(|(_, v)| cache_entry_total_bytes(v) > CLOSED_CACHE_MAX_BYTES)
                .map(|(k, _)| k.clone())
                .collect();
            if self.cache.len().saturating_sub(drop_keys.len()) > cache_cap {
                let keep_key = self.pick_closed_cache_keeper(ctx, active_dir_key.as_deref());
                drop_keys.extend(
                    self.cache
                        .iter()
                        .filter(|(k, v)| {
                            cache_entry_total_bytes(v) <= CLOSED_CACHE_MAX_BYTES
                                && keep_key.as_ref() != Some(*k)
                        })
                        .map(|(k, _)| k.clone()),
                );
            }
            let evicted: Vec<_> = drop_keys
                .into_iter()
                .filter_map(|k| self.cache.remove(&k).map(CachedReview::into_send))
                .collect();
            if !evicted.is_empty() {
                drop_off_ui(evicted);
            }
        } else {
            let active_ptr = self.active_files_ptr(ctx.active_session);
            let active_mode = self.active_mode(ctx.active_session);
            let keeper = self.pick_shown_cache_keeper(ctx, active_dir_key.as_deref(), active_mode, active_ptr);
            while self.cache.len() > cache_cap {
                let oldest = self
                    .cache
                    .iter()
                    .filter(|(k, _)| keeper.as_ref() != Some(*k))
                    .min_by_key(|(_, v)| v.seq)
                    .map(|(k, _)| k.clone());
                let Some(key) = oldest else { break };
                if let Some(evicted) = self.cache.remove(&key) {
                    evicted.drop_heavy_off_ui();
                }
            }
        }
        let pinned: Vec<_> = self.sessions.keys().filter(|id| self.is_heavy_pinned(id, ctx, mode)).cloned().collect();
        self.trim_suspended(&|id| pinned.iter().any(|p| p == id));
        if self.cache.capacity() > self.cache.len().max(REVIEW_CACHE_CAP) * 2 {
            self.cache.shrink_to(self.cache.len());
        }
        if self.sessions.capacity() > self.sessions.len().max(REVIEW_SESSIONS_CAP) * 2 {
            self.sessions.shrink_to(self.sessions.len());
        }
    }

    pub(crate) fn evict_inactive_sessions(host: &mut dyn crate::ReviewHost, keep: &str) {
        // Only walk mounted plugin surfaces when there is pressure to evict.
        let review = host.review();
        let active = host.active_session_id();
        if review.sessions.len() <= REVIEW_SESSIONS_CAP
            && !review.over_budget(&|id| review.sessions[id].retention.foreground())
        {
            return;
        }
        let visible = host.visible_diff_sessions();
        // A hidden badge refresh can land full hunks. Keep the session entry
        // for its caller, but charge its payload unless the diff is mounted.
        let mounted: Vec<_> = review.sessions.iter()
            .filter(|(id, sr)| sr.retention.foreground() || visible.contains(id))
            .map(|(id, _)| id.clone())
            .collect();
        let mut ids: Vec<_> = visible.iter().map(String::as_str).collect();
        ids.push(keep);
        let ctx = ReviewSweepContext { active_session: active, visible_sessions: &ids, ..Default::default() };
        let pins: Vec<_> = review.sessions.keys().filter(|id| review.is_session_pinned(id, ctx)).cloned().collect();
        let pinned = |id: &str| pins.iter().any(|p| p == id);
        let review = host.review_mut();
        while review.sessions.len() > REVIEW_SESSIONS_CAP {
            let asked = review.asked.as_ref().map(|(sid, ..)| sid);
            let oldest = review.sessions.iter()
                .filter(|(id, _)| !pinned(id) && asked != Some(*id))
                .min_by_key(|(_, sr)| sr.last_used)
                .map(|(id, _)| id.clone());
            let Some(id) = oldest else { break };
            if let Some(evicted) = review.sessions.remove(&id) { evicted.drop_heavy_off_ui(); }
        }
        review.trim_suspended(&|id| mounted.iter().any(|p| p == id));
        if review.sessions.capacity() > REVIEW_SESSIONS_CAP * 2 { review.sessions.shrink_to(REVIEW_SESSIONS_CAP); }
    }

    pub(crate) fn store_cache(&mut self, key: ReviewCacheKey, mut entry: CachedReview) {
        if meta_lines(&entry.meta) > REVIEW_CACHE_MAX_LINES || entry.bytes > REVIEW_CACHE_MAX_BYTES {
            entry.drop_heavy_off_ui();
            return;
        }
        self.cache_seq += 1;
        entry.seq = self.cache_seq;
        if let Some(replaced) = self.cache.insert(key, entry) { replaced.drop_heavy_off_ui(); }
        while self.cache.len() > REVIEW_CACHE_CAP
            || self.cache.values().map(|v| meta_lines(&v.meta)).sum::<usize>() > REVIEW_CACHE_MAX_LINES
            || self.cache.values().map(|v| v.bytes).sum::<usize>() > REVIEW_CACHE_MAX_BYTES
        {
            let Some(oldest) = self.cache.iter().min_by_key(|(_, v)| v.seq).map(|(k, _)| k.clone()) else { break };
            if let Some(evicted) = self.cache.remove(&oldest) { evicted.drop_heavy_off_ui(); }
        }
    }

    /// Whether `prune_cache` would remove any cached diff, VCS record, orphaned `waiting` key, or cold `full_texts`.
    pub fn has_prunable_cache(&self, keep_sessions: &HashSet<&str>, keep_dirs: &HashSet<String>) -> bool {
        self.cache.keys().any(|k| k.is_prunable(keep_sessions, keep_dirs))
            || self.vcs_cache.keys().any(|(_, dir)| !keep_dirs.contains(dir))
            || self.waiting.iter().any(|sid| !self.sessions.contains_key(sid))
            || self.sessions.iter().any(|(sid, sr)| !keep_sessions.contains(sid.as_str()) && sr.has_full_texts())
    }

    /// Drops cached diffs, VCS records, and cold full texts for sessions/directories outside the
    /// active/warm set (`App::rest`), keeping memory bounded when windows rest.
    pub fn prune_cache(&mut self, keep_sessions: &HashSet<&str>, keep_dirs: &HashSet<String>) {
        let drop_keys: Vec<ReviewCacheKey> = self.cache.keys().filter(|k| k.is_prunable(keep_sessions, keep_dirs)).cloned().collect();
        let evicted: Vec<_> = drop_keys.into_iter().filter_map(|k| self.cache.remove(&k).map(CachedReview::into_send)).collect();
        if !evicted.is_empty() { drop_off_ui(evicted); }
        self.vcs_cache.retain(|(_, dir), _| keep_dirs.contains(dir));
        self.waiting.retain(|sid| self.sessions.contains_key(sid));
        for (sid, sr) in &mut self.sessions {
            if !keep_sessions.contains(sid.as_str()) { sr.clear_full_texts(); }
        }
        if self.cache.capacity() > self.cache.len().max(REVIEW_CACHE_CAP) * 2 { self.cache.shrink_to(self.cache.len()); }
        if self.vcs_cache.capacity() > self.vcs_cache.len().max(8) * 2 { self.vcs_cache.shrink_to(self.vcs_cache.len()); }
        if self.sessions.capacity() > self.sessions.len().max(REVIEW_SESSIONS_CAP) * 2 { self.sessions.shrink_to(self.sessions.len()); }
    }
}

fn arc_meta_bytes(m: &Arc<ReviewFileMeta>, seen: &mut HashSet<usize>) -> usize {
    if seen.insert(Arc::as_ptr(m).addr()) {
        std::mem::size_of::<[usize; 2]>()
            .saturating_add(std::mem::size_of::<ReviewFileMeta>())
            .saturating_add(m.path.capacity())
    } else {
        0
    }
}

fn cache_entry_total_bytes(entry: &CachedReview) -> usize {
    let meta = entry.meta.iter().fold(
        entry.meta.len().saturating_mul(std::mem::size_of::<Arc<ReviewFileMeta>>()),
        |b, m| {
            b.saturating_add(std::mem::size_of::<[usize; 2]>())
                .saturating_add(std::mem::size_of::<ReviewFileMeta>())
                .saturating_add(m.path.capacity())
        },
    );
    let listed = entry.listed.iter().fold(
        entry.listed.len().saturating_mul(std::mem::size_of::<String>()),
        |b, s| b.saturating_add(s.capacity()),
    );
    let folders = entry.folders.iter().fold(
        entry.folders.capacity().saturating_mul(std::mem::size_of::<String>()),
        |b, s| b.saturating_add(s.capacity()),
    );
    entry
        .bytes
        .saturating_add(meta)
        .saturating_add(listed)
        .saturating_add(folders)
        .saturating_add(entry.branch_current.as_ref().map_or(0, String::capacity))
        .saturating_add(entry.branch_default.as_ref().map_or(0, String::capacity))
}

pub(crate) fn meta_slice_bytes(meta: &SharedSlice<Arc<ReviewFileMeta>>, seen: &mut HashSet<usize>) -> usize {
    if !meta.is_empty() && seen.insert(meta.as_ptr().addr()) {
        meta.iter().fold(
            meta.len().saturating_mul(std::mem::size_of::<Arc<ReviewFileMeta>>()),
            |b, m| b.saturating_add(arc_meta_bytes(m, seen)),
        )
    } else {
        0
    }
}

pub(crate) fn string_slice_bytes(list: &SharedSlice<String>, seen: &mut HashSet<usize>) -> usize {
    if !list.is_empty() && seen.insert(list.as_ptr().addr()) {
        list.iter().fold(
            list.len().saturating_mul(std::mem::size_of::<String>()),
            |b, s| b.saturating_add(s.capacity()),
        )
    } else {
        0
    }
}

pub(crate) fn tree_bytes(
    tree: &TreeModel<FileNode<Arc<ReviewFileMeta>>>,
    seen: &mut HashSet<usize>,
) -> usize {
    if tree.is_empty() {
        return 0;
    }
    // Per-node `FileNode<Arc<ReviewFileMeta>>` + `TreeState` internal node/id/index overhead.
    let mut total = tree
        .len()
        .saturating_mul(std::mem::size_of::<FileNode<Arc<ReviewFileMeta>>>() + 64);
    for root in tree.children(None) {
        for node in tree.subtree(root) {
            total = total
                .saturating_add(node.name.capacity())
                .saturating_add(node.path.capacity())
                .saturating_add(node.path.len())
                .saturating_add(node.data.as_ref().map_or(0, |m| arc_meta_bytes(m, seen)));
        }
    }
    total
}

pub(crate) fn session_extra_bytes(sid_cap: usize, sr: &SessionReview, seen: &mut HashSet<usize>) -> usize {
    let folders = sr
        .folders
        .capacity()
        .saturating_mul(std::mem::size_of::<String>() + std::mem::size_of::<Listing>() + 1)
        .saturating_add(sr.folders.keys().fold(0usize, |b, k| b.saturating_add(k.capacity())));
    sid_cap
        .saturating_add(sr.retention.bytes())
        .saturating_add(sr.git.estimated_bytes(seen))
        .saturating_add(sr.diffs.estimated_bytes_dedup(seen))
        .saturating_add(sr.narrow.estimated_bytes_dedup(seen))
        .saturating_add(meta_slice_bytes(&sr.meta, seen))
        .saturating_add(string_slice_bytes(&sr.listed, seen))
        .saturating_add(tree_bytes(&sr.tree, seen))
        .saturating_add(folders)
        .saturating_add(sr.active_path.as_ref().map_or(0, String::capacity))
        .saturating_add(sr.highlighted_filter_path.as_ref().map_or(0, String::capacity))
        .saturating_add(sr.branch_current.as_ref().map_or(0, String::capacity))
        .saturating_add(sr.branch_default.as_ref().map_or(0, String::capacity))
}

pub(crate) fn cache_entry_bytes(key: &ReviewCacheKey, entry: &CachedReview, seen: &mut HashSet<usize>) -> usize {
    let key_bytes = match key {
        ReviewCacheKey::Vcs { server_base, directory, .. } => {
            server_base.capacity().saturating_add(directory.capacity())
        }
        ReviewCacheKey::Turn { server_base, session_id } => {
            server_base.capacity().saturating_add(session_id.capacity())
        }
    };
    let files = if !entry.files.is_empty() && seen.insert(Rc::as_ptr(&entry.files).addr()) {
        entry.bytes
    } else {
        0
    };
    let folders = entry
        .folders
        .iter()
        .fold(entry.folders.capacity().saturating_mul(std::mem::size_of::<String>()), |b, s| {
            b.saturating_add(s.capacity())
        });
    key_bytes
        .saturating_add(files)
        .saturating_add(meta_slice_bytes(&entry.meta, seen))
        .saturating_add(string_slice_bytes(&entry.listed, seen))
        .saturating_add(folders)
        .saturating_add(entry.branch_current.as_ref().map_or(0, String::capacity))
        .saturating_add(entry.branch_default.as_ref().map_or(0, String::capacity))
}

pub(crate) fn vcs_cache_bytes(vcs_cache: &HashMap<(String, String), CachedVcs>) -> usize {
    let base = vcs_cache.capacity().saturating_mul(
        std::mem::size_of::<(String, String)>() + std::mem::size_of::<CachedVcs>() + 1,
    );
    vcs_cache.iter().fold(base, |a, ((srv, dir), v)| {
        a.saturating_add(srv.capacity())
            .saturating_add(dir.capacity())
            .saturating_add(v.branch_current.as_ref().map_or(0, String::capacity))
            .saturating_add(v.branch_default.as_ref().map_or(0, String::capacity))
    })
}
