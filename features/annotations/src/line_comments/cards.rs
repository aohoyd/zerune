//! Keep a session's stored line comments, focus, and composer cards in sync.

use opencode_kit::model::{CommentOrigin, DiffSide, FileComment, PromptComment};
use opencode_kit::servers::ServerKey;
use rune::Tx;
use rune_kit::diff::Side;

use super::{LineComment, LineComments, LineCommentsHost, Range, Spot, Surface, focus, resolve_bucket, session_bucket};

pub(crate) fn ordered_selection(selection: Range) -> ((u32, u32), Option<DiffSide>, Option<DiffSide>) {
    let to_side = |s| match s {
        Side::Old => DiffSide::Deletions,
        Side::New => DiffSide::Additions,
    };
    let (mut start, mut end) = (selection.start, selection.end);
    let mut side = selection.side.map(to_side);
    let mut end_side = selection.end_side.map(to_side).or(side);
    if start > end {
        std::mem::swap(&mut start, &mut end);
        std::mem::swap(&mut side, &mut end_side);
    }
    ((start, end), side, end_side.filter(|&s| Some(s) != side))
}

fn is_active_composer(host: &dyn LineCommentsHost, server: &ServerKey, sid: &str) -> bool {
    host.active_session_id() == Some(sid)
        && host.same_peer_key(server, &host.active_server())
        && host.spot_on_active_server(&Spot {
            server: server.clone(),
            session: sid.to_owned(),
            surface: Surface::Files,
            path: String::new(),
        })
}

fn step_focus(lc: &mut LineComments, bucket: &ServerKey, sid: &str, event: focus::Event, tx: &mut Tx) {
    let session = lc.by_server.entry(bucket.clone()).or_default().entry(sid.to_owned()).or_default();
    drop(focus::step(&mut lc.focus_seq, &mut session.focus, event));
    lc.sync_focus_wake(tx);
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn store_and_attach_comment(
    host: &mut dyn LineCommentsHost, server: &ServerKey, sid: &str, id: String, file: String,
    selection: Range, comment: String, preview: Option<String>, origin: Option<CommentOrigin>,
    tx: &mut Tx,
) -> Option<u64> {
    let (time, now) = (host.now_ms(), tx.clock());
    let bucket = resolve_bucket(host, server);
    let had_tombstones = host.line_comments_untracked().saved.has_deleted_ids();
    {
        let lc = host.line_comments_mut();
        if had_tombstones {
            lc.saved.unrecord_deleted_comment(&bucket, sid, &id, |a, b| a == b);
            if &bucket != server {
                lc.saved.unrecord_deleted_comment(server, sid, &id, |a, b| a == b);
            }
        }
        lc.by_server.entry(bucket.clone()).or_default().entry(sid.to_owned()).or_default().push(LineComment {
            id: id.clone(), file: file.clone(), selection, comment: comment.clone(), time,
        });
        lc.saved.touch(&bucket, sid);
        step_focus(lc, &bucket, sid, focus::Event::Set(Some(focus::Target { file: file.clone(), id: id.clone() }), now), tx);
    }
    if !is_active_composer(host, server, sid) {
        return None;
    }
    if let Some(key) = update_card_comment(host, &id, selection, &comment, preview.as_deref()) {
        return Some(key);
    }
    let (lines, side, end_side) = ordered_selection(selection);
    Some(host.quotes_mut().push(FileComment {
        path: file, lines: Some(lines), side, end_side, comment, preview, origin, id: Some(id),
    }))
}

pub(crate) enum Attachment {
    NewDraft,
    Existing,
    Selection(String),
}

pub(crate) fn attach_comment(
    host: &mut dyn LineCommentsHost, spot: &Spot, id: String, selection: Range,
    comment: String, attachment: Attachment, tx: &mut Tx,
) -> u64 {
    let (sid, file) = (spot.session.as_str(), &spot.path);
    let bucket = resolve_bucket(host, &spot.server);
    let (time, now) = (host.now_ms(), tx.clock());
    {
        let lc = host.line_comments_mut();
        if matches!(attachment, Attachment::NewDraft) {
            lc.by_server.entry(bucket.clone()).or_default().entry(sid.to_owned()).or_default().push(LineComment {
                id: id.clone(), file: file.clone(), selection, comment: comment.clone(), time,
            });
            lc.saved.touch(&bucket, sid);
        }
        step_focus(lc, &bucket, sid, focus::Event::Set(Some(focus::Target { file: file.clone(), id: id.clone() }), now), tx);
    }
    let (_, side, end_side) = ordered_selection(selection);
    // The single file range in packages/desktop/features/annotations/src/line_comments/cards.rs
    // cannot represent a deletion and an addition. Keep both ends in the preview.
    let lines = (!selection.crosses_sides()).then(|| selection.ordered());
    let preview = match attachment {
        Attachment::Selection(text) => Some(text),
        _ => host.line_preview(spot, selection).or_else(|| lines.is_none().then(|| selection.label())),
    };
    host.quotes_mut().push(FileComment {
        path: file.clone(), lines, side, end_side, comment, preview, origin: Some(spot.surface.origin()), id: Some(id),
    })
}

/// Draft-only comments can outlive the composer that originally held their card.
pub fn reattach_draft(host: &mut dyn LineCommentsHost, sid: &str, id: &str, tx: &mut Tx) {
    if collect_draft(host, sid, id, tx) {
        host.set_composer_focused(true);
        tx.focus("prompt", tx.by_keys());
    }
}

/// Attach without moving the keyboard out of Review.
pub fn collect_draft(host: &mut dyn LineCommentsHost, sid: &str, id: &str, tx: &mut Tx) -> bool {
    if host.quote_session() != Some(sid) {
        return false;
    }
    let server = host.active_server();
    let bucket = resolve_bucket(host, &server);
    let Some(c) = host.line_comments().session(&bucket, sid).and_then(|s| s.list.iter().find(|c| c.id == id)) else { return false };
    if !host.quotes().items.iter().any(|q| q.comment.file().and_then(|f| f.id.as_deref()) == Some(id)) {
        let surface = if c.selection.side.is_some() { Surface::Review } else { Surface::Files };
        let spot = Spot { server, session: sid.into(), surface, path: c.file.clone() };
        let (selection, comment) = (c.selection, c.comment.clone());
        let key = attach_comment(host, &spot, id.into(), selection, comment, Attachment::Existing, tx);
        host.stash_review_card(sid, key);
    }
    tx.instant();
    true
}

fn trim_comment_buf(buf: &mut String) {
    if buf.capacity() > 4096 && buf.len() < 512 {
        buf.shrink_to(512);
    }
}

fn update_card_comment(host: &mut dyn LineCommentsHost, id: &str, selection: Range, comment: &str, preview: Option<&str>) -> Option<u64> {
    let (_, side, end_side) = ordered_selection(selection);
    let mut key = None;
    for item in &mut host.quotes_mut().items {
        if let PromptComment::File(f) = &mut item.comment
            && f.id.as_deref() == Some(id)
        {
            comment.clone_into(&mut f.comment);
            trim_comment_buf(&mut f.comment);
            key = Some(item.key);
            if crate::selection_composer::file_excerpt(f).is_some() { continue; }
            f.side = side;
            f.end_side = end_side;
            // A card restored from an older draft can still have a numeric range.
            if selection.crosses_sides() && f.lines.is_some() {
                f.lines = None;
                if preview.is_none() { f.preview = Some(selection.label()); }
            }
            if let Some(p) = preview {
                if let Some(buf) = &mut f.preview {
                    p.clone_into(buf);
                    trim_comment_buf(buf);
                } else {
                    f.preview = Some(p.to_owned());
                }
            }
        }
    }
    key
}

/// `comment.add` and `composer.attach`: the comment shows under its lines and waits in the
/// composer as a card, and the view that wrote it reveals it (`focus.set`). When `send` is true
/// (`Mod+Enter`, `UP-137`), sends it straight to the session.
pub(super) fn add_line_comment(host: &mut dyn LineCommentsHost, spot: &Spot, selection: Range, comment: String, send: bool, tx: &mut Tx) {
    if !is_active_composer(host, &spot.server, &spot.session) { return; }
    // The durable store is shared across windows and plugin callers.
    let id = format!("lc-{}", opencode_kit::client::message_id());
    let shared = host.save_line_comment(spot, &id, selection, &comment);
    let attachment = if shared { Attachment::Existing } else { Attachment::NewDraft };
    let key = attach_comment(host, spot, id.clone(), selection, comment, attachment, tx);
    if send {
        send_card(host, spot, &id, key, tx);
    }
    if shared {
        host.stash_review_card(&spot.session, key);
    }
}

fn send_card(host: &mut dyn LineCommentsHost, spot: &Spot, id: &str, key: u64, tx: &mut Tx) {
    if host.send_comment(key, Some(&spot.field_key()), tx).is_some()
        && !host.awaits_comment_receipt(&spot.session)
    {
        remove_line_comment(host, &spot.server, &spot.session, id);
    }
}

/// `comment.update` and `composer.update`; when `send` is true (`Mod+Enter`), sends the updated
/// comment straight to the session.
pub(super) fn update_line_comment(host: &mut dyn LineCommentsHost, spot: &Spot, id: &str, selection: Range, comment: String, send: bool, tx: &mut Tx) {
    if host.line_comments().reviews.get(id).is_some() {
        if let Some(key) = host.edit_line_comment(&spot.session, id, &comment, send) && send {
            send_card(host, spot, id, key, tx);
            host.stash_review_card(&spot.session, key);
        }
        return;
    }
    let preview = host.line_preview(spot, selection);
    if let Some(bucket) = session_bucket(host, &spot.server, &spot.session) {
        let lc = host.line_comments_mut();
        if let Some(c) = lc.by_server.get_mut(&bucket).and_then(|m| m.get_mut(&spot.session)).and_then(|s| s.list.iter_mut().find(|c| c.id == id)) {
            c.comment.clone_from(&comment);
            trim_comment_buf(&mut c.comment);
            lc.saved.touch(&bucket, &spot.session);
        }
    }
    let key = is_active_composer(host, &spot.server, &spot.session)
        .then(|| update_card_comment(host, id, selection, &comment, preview.as_deref()))
        .flatten();
    let from = spot.field_key();
    if send && let Some(key) = key && host.send_comment(key, Some(&from), tx).is_some() {
        remove_line_comment(host, &spot.server, &spot.session, id);
        if host.line_comments_untracked().focus_wake.get().is_some() {
            host.line_comments_untracked().sync_focus_wake(tx);
        }
    }
}

/// Adds a draft line comment with caller-chosen `id` into the unified session store and (when
/// active) composer cards, persisting it and revealing it via the focus machine.
#[allow(clippy::too_many_arguments)]
pub fn add_comment_with_id(
    host: &mut dyn LineCommentsHost, server: &ServerKey, sid: &str, id: String, file: String,
    selection: Range, comment: String, origin: Option<CommentOrigin>, tx: &mut Tx,
) {
    let surface = if origin == Some(CommentOrigin::Review) { Surface::Review } else { Surface::Files };
    let preview = host.line_preview(
        &Spot { server: server.clone(), session: sid.to_owned(), surface, path: file.clone() },
        selection,
    );
    let _ = store_and_attach_comment(host, server, sid, id, file, selection, comment, preview, origin.or(Some(CommentOrigin::File)), tx);
}

/// Updates draft line comment `id` on `(server, sid)` in both the unified comment store and (when
/// active) its matching composer card. Returns `true` when found.
pub fn update_comment_by_id(host: &mut dyn LineCommentsHost, server: &ServerKey, sid: &str, id: &str, comment: String) -> bool {
    let Some(bucket) = session_bucket(host, server, sid) else {
        return false;
    };
    let selection = {
        let lc = host.line_comments_mut();
        let Some(c) = lc.by_server.get_mut(&bucket).and_then(|m| m.get_mut(sid)).and_then(|s| s.list.iter_mut().find(|c| c.id == id)) else {
            return false;
        };
        c.comment.clone_from(&comment);
        trim_comment_buf(&mut c.comment);
        lc.saved.touch(&bucket, sid);
        c.selection
    };
    if is_active_composer(host, server, sid) {
        update_card_comment(host, id, selection, &comment, None);
    }
    true
}

/// Returns the active or pending-focus draft comment id for `(server, sid)`.
pub fn focused_comment_id<'a>(lc: &'a LineComments, server: &ServerKey, sid: &str) -> Option<&'a str> {
    focused_comment_id_matching(lc, server, sid, |a, b| a == b)
}

/// Like [`focused_comment_id`], matching equivalent peer keys via `same_peer`.
pub fn focused_comment_id_matching<'a>(
    lc: &'a LineComments, server: &ServerKey, sid: &str, same_peer: impl Fn(&ServerKey, &ServerKey) -> bool,
) -> Option<&'a str> {
    let s = lc.session_matching(server, sid, same_peer)?;
    s.focus.active().or_else(|| s.focus.target()).map(|t| t.id.as_str())
}

/// Focuses and reveals draft comment `id` on `(server, sid)`, or clears focus when `None`.
pub fn set_focused_comment(host: &mut dyn LineCommentsHost, server: &ServerKey, sid: &str, id: Option<&str>, tx: &mut Tx) {
    let active = is_active_composer(host, server, sid);
    let Some(id) = id else {
        let bucket = session_bucket(host, server, sid);
        let clear_card = active
            && host.line_comments_untracked().has_active_card_for(server, |a, b| host.same_peer_key(a, b));
        if clear_card || bucket.is_some() {
            let lc = host.line_comments_mut();
            if clear_card {
                lc.active_card = None;
            }
            if let Some(bucket) = bucket
                && let Some(session) = lc.by_server.get_mut(&bucket).and_then(|m| m.get_mut(sid))
            {
                let was_pending = session.focus.target().is_some();
                drop(focus::step(&mut lc.focus_seq, &mut session.focus, focus::Event::Reset));
                if was_pending {
                    lc.sync_focus_wake(tx);
                }
            }
        }
        return;
    };
    let Some(file) = host
        .line_comments()
        .session_matching(server, sid, |a, b| host.same_peer_key(a, b))
        .and_then(|s| s.list.iter().find(|c| c.id == id))
        .map(|c| c.file.clone())
    else {
        return;
    };
    let (card_key, origin) = if active {
        host.quotes()
            .items
            .iter()
            .find(|q| q.comment.file().is_some_and(|f| f.id.as_deref() == Some(id)))
            .map(|q| (Some(q.key), q.comment.file().and_then(|f| f.origin)))
            .unwrap_or((None, None))
    } else {
        (None, None)
    };
    host.open_comment_source(server, sid, &file, origin, tx);
    let now = tx.clock();
    let bucket = resolve_bucket(host, server);
    let clear_card = active
        && card_key.is_none()
        && host.line_comments_untracked().has_active_card_for(server, |a, b| host.same_peer_key(a, b));
    let lc = host.line_comments_mut();
    if active {
        if let Some(key) = card_key {
            lc.active_card = Some((bucket.clone(), key));
        } else if clear_card {
            lc.active_card = None;
        }
    }
    step_focus(lc, &bucket, sid, focus::Event::Opened(focus::Target { file, id: id.to_owned() }, now), tx);
}

/// `comment.remove` and `composer.detach`.
pub fn remove_line_comment(host: &mut dyn LineCommentsHost, server: &ServerKey, sid: &str, id: &str) {
    close_draft(host, server, sid, id, super::review::Close::Remove);
}

pub(super) fn close_draft(
    host: &mut dyn LineCommentsHost, server: &ServerKey, sid: &str, id: &str, action: super::review::Close,
) {
    let active = is_active_composer(host, server, sid);
    let removed_card = active
        .then(|| {
            host.quotes()
                .items
                .iter()
                .find(|q| q.comment.file().is_some_and(|f| f.id.as_deref() == Some(id)))
                .map(|q| q.key)
        })
        .flatten();
    let clear_card = removed_card.is_some_and(|key| {
        host.line_comments_untracked().active_card_for(server, |a, b| host.same_peer_key(a, b)) == Some(key)
    });
    let need_fence = host.persists()
        && host.line_comments_untracked().saved.needs_delete_fence(server, sid, id, |a, b| host.same_peer_key(a, b));
    let bucket = session_bucket(host, server, sid);
    if clear_card || bucket.is_some() || need_fence {
        let lc = host.line_comments_mut();
        if clear_card {
            lc.active_card = None;
        }
        if let Some(bucket) = bucket
            && let Some(session) = lc.by_server.get_mut(&bucket).and_then(|m| m.get_mut(sid))
            && let Some(gone) = session.remove_by_id(id)
        {
            drop(focus::step(&mut lc.focus_seq, &mut session.focus, focus::Event::Removed(focus::Target { file: gone.file, id: gone.id })));
            lc.saved.touch(&bucket, sid);
        }
        if need_fence {
            lc.saved.push_deleted_comment(server, sid, id);
        }
    }
    if active && matches!(action, super::review::Close::Remove) {
        host.quotes_mut().items.retain(|q| q.comment.file().is_none_or(|f| f.id.as_deref() != Some(id)));
    }
}

/// A sent prompt took the session's comments with it (`input.comments.clear()`).
pub fn clear_line_comments(host: &mut dyn LineCommentsHost, server: &ServerKey, sid: &str) {
    let need_fence = host.persists()
        && host.line_comments_untracked().saved.needs_clear_fence(server, sid, |a, b| host.same_peer_key(a, b));
    let bucket = session_bucket(host, server, sid);
    if bucket.is_none() && !need_fence {
        return;
    }
    let lc = host.line_comments_mut();
    if let Some(bucket) = bucket
        && let Some(session) = lc.by_server.get_mut(&bucket).and_then(|m| m.get_mut(sid))
    {
        session.clear_list();
        drop(focus::step(&mut lc.focus_seq, &mut session.focus, focus::Event::Reset));
        lc.saved.touch(&bucket, sid);
    }
    if need_fence {
        lc.saved.push_cleared_session(server, sid);
    }
}

fn clear_active_card_if(host: &mut dyn LineCommentsHost, server: &ServerKey, key: u64) {
    if host.line_comments_untracked().active_card_for(server, |a, b| host.same_peer_key(a, b)) == Some(key) {
        host.line_comments_mut().active_card = None;
    }
}

/// A composer card's click (`toggleContext`, `openComment`): it lights or goes dark, and the
/// view the comment was written in opens its file and reveals it.
pub fn open_line_comment_card(host: &mut dyn LineCommentsHost, key: u64, tx: &mut Tx) {
    let server = host.active_server();
    let sid = host.active_session_id().map(str::to_owned);
    let server_ok = match sid.as_deref() {
        Some(sid) => is_active_composer(host, &server, sid),
        None => host.spot_on_active_server(&Spot {
            server: server.clone(),
            session: String::new(),
            surface: Surface::Files,
            path: String::new(),
        }),
    };
    if !server_ok {
        return;
    }
    tx.instant();
    let bucket = resolve_bucket(host, &server);
    let is_same = host.line_comments_untracked().active_card_for(&server, |a, b| host.same_peer_key(a, b)) == Some(key);
    host.line_comments_mut().active_card = if is_same { None } else { Some((bucket.clone(), key)) };
    let Some(f) = host.quotes().items.iter().find(|q| q.key == key).and_then(|q| q.comment.file()).cloned() else { return };
    let (Some(id), Some(sid)) = (f.id.clone(), sid) else { return };
    host.open_comment_source(&server, &sid, &f.path, f.origin, tx);
    let now = tx.clock();
    step_focus(host.line_comments_mut(), &bucket, &sid, focus::Event::Opened(focus::Target { file: f.path, id }, now), tx);
}

/// Detach the composer card and discard only a draft-only comment.
pub fn remove_line_comment_card(host: &mut dyn LineCommentsHost, key: u64) {
    let server = host.active_server();
    let Some(id) = host
        .quotes()
        .items
        .iter()
        .find(|q| q.key == key)
        .and_then(|q| q.comment.file())
        .and_then(|f| f.id.clone())
    else {
        host.quotes_mut().remove(key);
        clear_active_card_if(host, &server, key);
        return;
    };
    let Some(sid) = host.active_session_id().map(str::to_owned) else {
        host.quotes_mut().remove(key);
        clear_active_card_if(host, &server, key);
        return;
    };
    if !is_active_composer(host, &server, &sid) {
        return;
    }
    remove_line_comment(host, &server, &sid, &id);
    clear_active_card_if(host, &server, key);
}

#[cfg(target_arch = "wasm32")]
pub(super) fn ensure_session(
    by_server: &mut std::collections::HashMap<ServerKey, std::collections::HashMap<String, super::SessionComments>>,
    bucket: ServerKey,
    session: String,
) -> &mut super::SessionComments {
    by_server.entry(bucket).or_default().entry(session).or_default()
}

#[cfg(target_arch = "wasm32")]
pub(super) fn hooks() -> super::CardsHooks {
    super::CardsHooks {
        add: add_line_comment,
        update: update_line_comment,
        remove: remove_line_comment,
        ensure_session,
    }
}

/// Expires any elapsed `Focus::Pending` targets while the lazy UI chunk is unloaded on `wasm32`,
/// syncing or cancelling `LINE_CMT_FOCUS_WAKE_KEY` without loading `reveal` or `resync`.
#[cfg(target_arch = "wasm32")]
pub fn expire_pending_focus(host: &mut dyn LineCommentsHost, tx: &mut Tx) -> bool {
    let lc = host.line_comments_untracked();
    if lc.by_server.is_empty() || lc.focus_wake.get().is_none() {
        return false;
    }
    let now = tx.clock();
    let expired: Vec<(ServerKey, String, rune::machine::Attempt)> = lc
        .by_server
        .iter()
        .flat_map(|(srv, sessions)| {
            sessions.iter().filter_map(move |(sid, c)| {
                let (attempt, due) = c.focus.deadline()?;
                (now + 1e-3 >= due).then(|| (srv.clone(), sid.clone(), attempt))
            })
        })
        .collect();
    let mut changed = false;
    if !expired.is_empty() {
        let lc = host.line_comments_mut();
        for (server, sid, attempt) in expired {
            if let Some(c) = lc.by_server.get_mut(&server).and_then(|m| m.get_mut(&sid)) {
                drop(focus::step(&mut lc.focus_seq, &mut c.focus, focus::Event::TimedOut { attempt, now }));
                lc.poll.clear_focus_clean();
                changed = true;
            }
        }
    }
    if changed || host.line_comments_untracked().focus_wake.get().is_some_and(|due| now + 1e-3 >= due) {
        host.line_comments_untracked().sync_focus_wake(tx);
    }
    changed
}
