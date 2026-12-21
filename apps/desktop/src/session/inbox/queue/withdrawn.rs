//! A withdrawal can finish in a parked server checkout while the same session ID is
//! visible on another server. Keep background withdrawals under their full window tab key.
use super::{App, Attachment, PathAttachment, PromptComment, Route, Slot, machine};
use opencode_kit::servers::TabKey;
use serde::{Deserialize, Serialize};

pub(super) static CHECKED: Slot<Option<TabKey>> = Slot::new();

pub(super) fn shown(app: &App, session: &str) -> bool {
    let Route::Session { server, id } = &*app.route else { return false };
    id == session && server == crate::servers::runtime::active(app)
        && super::drafts::composer_holds_session(app, id)
}

pub(super) fn same_note(a: &PromptComment, b: &PromptComment) -> bool {
    match (a.note(), b.note()) {
        (Some(a), Some(b)) if a.review_comment_id.is_some() => a.review_comment_id == b.review_comment_id,
        _ => a == b,
    }
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Draft {
    pub text: String,
    pub files: Vec<Attachment>,
    pub paths: Vec<PathAttachment>,
    pub notes: Vec<PromptComment>,
}

fn location(app: &App, tab: &TabKey) -> (String, String) {
    (opencode_storage::window_namespace(&app.window.id), format!("withdrawn-draft:{}", tab.encode()))
}

pub(super) fn defer(app: &mut App, session: &str, change: impl FnOnce(&mut Draft)) {
    let tab = TabKey::session(crate::servers::runtime::active(app).clone(), session);
    let (ns, key) = location(app, &tab);
    let mut draft = crate::storage::text(&ns, &key).and_then(|row| serde_json::from_str(&row).ok()).unwrap_or_default();
    change(&mut draft);
    crate::storage::set_json(&ns, &key, &serde_json::json!(draft));
    if app.kernel.slots.get(&CHECKED).as_ref() == Some(&tab) {
        *app.kernel.slots.get_mut(&CHECKED) = None;
    }
}

pub(super) fn poll(app: &mut App) -> bool {
    let Route::Session { server, id } = &*app.route else { return false };
    if matches!(app.kernel.slots.get(&CHECKED), Some(TabKey::Session { server: last, session_id }) if last == server && session_id == id) { return false; }
    if !shown(app, id) || !crate::storage::is_ready() { return false; }
    let tab = TabKey::session(server.clone(), id.clone());
    let (ns, key) = location(app, &tab);
    *app.kernel.slots.get_mut(&CHECKED) = Some(tab);
    let Some(draft) = crate::storage::text(&ns, &key).and_then(|row| serde_json::from_str::<Draft>(&row).ok()) else { return false };
    if !draft.text.is_empty() {
        let merged = machine::merged_text(&app.composer.text, &draft.text);
        app.composer.replace_text(merged);
    }
    app.composer_ext.attach.files.extend(draft.files);
    app.composer_ext.attach.paths.extend(draft.paths);
    let quotes = app.kernel.slots.get_mut(&crate::quote::QUOTE);
    for note in draft.notes {
        if !quotes.items.iter().any(|q| same_note(&q.comment, &note)) { quotes.push(note); }
    }
    crate::storage::delete(&ns, &key);
    true
}

pub(super) fn restore_review_notes(app: &mut App, session: &str, admission: &str) {
    // Prefer the local journal, then recover the note from the server's admission.
    let wire = opencode_kit::model::user_comments(admission);
    let source = app.unsent.get(admission)
        .filter(|s| s.session == session)
        .and_then(|s| s.prompt.as_ref())
        .map_or(wire.as_ref(), |p| p.comments.as_slice());
    let notes = if editable(source) {
        source.to_vec()
    } else {
        source.iter().filter(|c| c.note().is_some_and(|n| n.origin == "review")).cloned().collect()
    };
    restore(app, session, notes);
}

pub(super) fn restore(app: &mut App, session: &str, notes: Vec<PromptComment>) {
    if notes.is_empty() { return; }
    if shown(app, session) {
        let quotes = app.kernel.slots.get_mut(&crate::quote::QUOTE);
        for note in notes {
            if !quotes.items.iter().any(|q| same_note(&q.comment, &note)) {
                quotes.push(note);
            }
        }
    } else {
        defer(app, session, |draft| {
            for note in notes {
                if !draft.notes.iter().any(|q| same_note(q, &note)) { draft.notes.push(note); }
            }
        });
    }
}

// packages/app/src/session/composer/queue.ts edits the displayed text. Quotes
// precede that text on the wire, so reload the ordered cards separately.
pub(super) fn editable(comments: &[PromptComment]) -> bool {
    comments.iter().any(|comment| comment.quote().is_some())
}

pub(super) fn edit_context(app: &mut App) -> Option<Vec<PromptComment>> {
    let mut selected = app.kernel.slots.get(&crate::quote::QUOTE).quotes();
    let loaded = app.active_session_id().and_then(|id| super::QueueHost::queue_ops(app).get(id))
        .and_then(machine::Queue::edit).is_some_and(|edit| !edit.loaded.quotes.is_empty());
    if !loaded && !editable(&selected) {
        selected.retain(|c| c.note().is_some_and(|n| n.review_draft.is_some()));
    }
    crate::session::composer::review_attachment::freeze(app, &mut selected).then_some(selected)
}
