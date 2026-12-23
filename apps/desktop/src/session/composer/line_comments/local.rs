//! packages/desktop/features/annotations/src/line_comments/cards.rs gives each
//! attachment its comment ID. A local review keeps owning the row after delivery.
use super::{LINE_COMMENTS, Range, Spot, Surface, review};
use crate::{
    App,
    plugin_host::services::comments::reviews::{InputPlacement, Target, local},
    queue::{QueueHost, machine::State},
    quote::{QUOTE, QuoteHost},
    review::{ReviewHost, context},
};
use opencode_kit::{
    model::{CommentOrigin, DiffSide, FileComment, NoteComment, PromptComment},
    path,
};
use rune_kit::diff::Side;

/// Files paths are relative to the session, while Review paths start at the checkout root.
pub(crate) fn repository_path(app: &App, sid: &str, file: &str) -> Option<String> {
    let dir = &app.session(sid)?.directory;
    let root = app.session_project_root(sid)?;
    let absolute = path::absolute(dir, file);
    let rel = path::strip_dir(&absolute, &root)?.replace('\\', "/");
    local::valid_path(&rel).then_some(rel)
}

/// Resolve the outgoing source before handing it to the writer. Keep the
/// displayed path on the card so Review can still focus a renamed file.
pub(crate) fn delivery_path(app: &App, directory: &str, f: &FileComment) -> String {
    if f.origin == Some(CommentOrigin::Review)
        && let Some(sid) = app.active_session_id()
        && let Some(root) = app.session_project_root(sid)
    {
        let row = f.id.as_deref().and_then(|id| owned(app, sid, id));
        let source = match row.map(|c| &c.placement) {
            Some(review::Placement::Line { path, .. } | review::Placement::File { path }) => path,
            _ => &f.path,
        };
        return path::absolute(&root, source);
    }
    path::absolute(directory, &f.path)
}

fn excerpt<'a>(start: u32, end: u32, line: impl Fn(u32) -> Option<&'a str>) -> Option<String> {
    let mut text = String::new();
    for n in start..=end {
        let line = line(n)?;
        if n > start {
            text.push('\n');
        }
        if text.len() + line.len() > local::MAX_EXCERPT {
            return None;
        }
        text.push_str(line);
    }
    Some(text)
}

fn selection(app: &App, spot: &Spot, range: Range) -> Option<InputPlacement> {
    let sid = &spot.session;
    let (a, b) = range.ordered();
    let side = range.anchor_side();
    let mut path = match spot.surface {
        Surface::Files => repository_path(app, sid, &spot.path)?,
        _ => spot.path.clone(),
    };
    if range.crosses_sides() || b - a >= local::MAX_LINES {
        return Some(InputPlacement::File { path });
    }
    let (text, version) = selected(app, spot, range, &mut path).unwrap_or_default();
    Some(InputPlacement::Inline {
        path,
        side: if side == Side::Old {
            review::Side::Old
        } else {
            review::Side::New
        },
        start_line: a,
        end_line: Some(b),
        excerpt: text,
        other_path: None,
        source_version: version,
    })
}

fn selected(
    app: &App,
    spot: &Spot,
    range: Range,
    path: &mut String,
) -> Option<(Option<String>, Option<String>)> {
    let sid = &spot.session;
    let (a, b) = range.ordered();
    let side = range.anchor_side();
    Some(match spot.surface {
        Surface::Files => {
            let docs = &app
                .kernel
                .slots
                .get(&crate::files::FILES)
                .sessions
                .get(sid)?
                .docs;
            let file = docs.get(&spot.path)?;
            (
                excerpt(a, b, |n| file.line(n)),
                context::selected_source_version(file.text()),
            )
        }
        Surface::Review | Surface::Narrow => {
            let sr = app
                .kernel
                .slots
                .get(&crate::review::REVIEW)
                .sessions
                .get(sid)?;
            let doc = if spot.surface == Surface::Narrow {
                sr.narrow.diff(path)?
            } else {
                sr.display()
            };
            let index = doc.file_index(path)?;
            let file = &doc.files()[index];
            if side == Side::Old
                && let Some(old) = &file.old_path
            {
                path.clone_from(old);
            }
            (
                excerpt(a, b, |n| doc.side_line(index, side, n)),
                context::anchor_version(app, sid, path, side),
            )
        }
    })
}

pub(super) fn selection_lines(app: &App, spot: &Spot, range: Range) -> Option<Box<str>> {
    if spot.surface == Surface::Files {
        return None;
    }
    let InputPlacement::Inline { excerpt, .. } = selection(app, spot, range)? else { return None };
    excerpt.map(String::into_boxed_str)
}

pub(crate) fn follow_up_target<'a>(app: &'a App, sid: &str, id: &str) -> Option<(&'a str, String)> {
    if let Some(c) = owned(app, sid, id) {
        let key = match c.author {
            review::Author::User => "line-comment",
            review::Author::Agent { .. } => "review-note",
        };
        return (c.resolution == review::Resolution::Open).then(|| (c.body.as_str(), format!("{key}-{id}")));
    }
    let session = app.kernel.slots.get(&LINE_COMMENTS).session(&app.comment_server_for_session(sid), sid)?;
    Some((&session.list().iter().find(|c| c.id == id)?.comment, format!("line-comment-{id}")))
}

pub(super) fn save_context(
    app: &mut App, sid: &str, target: super::selection_composer::ReviewContext, body: &str,
) -> bool {
    use super::selection_composer::ReviewContext;
    let id = format!("lc-{}", opencode_kit::client::message_id());
    let placement = match &target {
        ReviewContext::File(path) => InputPlacement::File { path: path.clone() },
        ReviewContext::FollowUp(parent) => {
            // Preserve the original evidence even if this card has moved in
            // the working copy. A local follow-up is independently resolvable.
            if let Some(c) = owned(app, sid, parent).filter(|c| c.resolution == review::Resolution::Open) {
                match &c.placement {
                    review::Placement::General => InputPlacement::General,
                    review::Placement::File { path } => InputPlacement::File { path: path.clone() },
                    review::Placement::Line { path, side, start_line, end_line, excerpt, source_version, .. } =>
                        InputPlacement::Inline {
                            path: path.clone(), side: *side, start_line: *start_line,
                            end_line: Some(*end_line), excerpt: Some(excerpt.clone()),
                            source_version: source_version.clone(), other_path: None,
                        },
                    _ => return false,
                }
            } else {
                let server = app.comment_server_for_session(sid);
                let Some(c) = app.kernel.slots.get(&LINE_COMMENTS).session(&server, sid)
                    .and_then(|s| s.list().iter().find(|c| c.id == *parent)) else { return false };
                let spot = Spot { server, session: sid.into(), surface: Surface::Review, path: c.file.clone() };
                return save(app, &spot, &id, c.selection, body, None);
            }
        }
    };
    let after = match target {
        ReviewContext::File(_) => None,
        ReviewContext::FollowUp(parent) => Some(parent.into_boxed_str()),
    };
    store(app, sid, &id, body, placement, None, after)
}

pub(super) fn save(
    app: &mut App, spot: &Spot, id: &str, range: Range, body: &str, selected: Option<(&str, &str)>,
) -> bool {
    let Some(placement) = selection(app, spot, range) else {
        return false;
    };
    // A selection editor can survive a refresh. Never publish replacement
    // lines or use a partial quote as evidence for a complete line.
    if let Some((selected, original)) = selected {
        let InputPlacement::Inline { excerpt: Some(lines), .. } = &placement else {
            return false;
        };
        if lines != original {
            return false;
        }
        let selected = selected.replace("\r\n", "\n");
        let selected = selected.strip_suffix('\n').unwrap_or(&selected);
        if selected.is_empty() || selected.lines().count() != lines.split('\n').count() || !lines.contains(selected) {
            return false;
        }
    }
    store(app, &spot.session, id, body, placement, selected.map(|(quote, _)| quote), None)
}

fn store(app: &mut App, sid: &str, id: &str, body: &str, placement: InputPlacement, quote: Option<&str>, after: Option<Box<str>>) -> bool {
    let Ok(mut comment) = local::make(
        app,
        id.into(),
        sid,
        Target::Local,
        body.into(),
        review::Author::User,
        placement,
    ) else {
        return false;
    };
    comment.after_id = after;
    if let Some(selected) = quote
        && let review::Placement::Line { quote, .. } = &mut comment.placement
    {
        *quote = Some(selected.into());
    }
    local::capture::insert(app, comment, local::capture::Caller::Plugin, None);
    true
}

fn card(comment: &review::Comment) -> Option<PromptComment> {
    let (path, lines, side, preview) = match &comment.placement {
        review::Placement::General => {
            return Some(
                NoteComment {
                    origin: "local-review".into(),
                    review_comment_id: Some(comment.id.clone()),
                    label: "General comment".into(),
                    subject: "this review".into(),
                    comment: comment.body.clone(),
                    ..Default::default()
                }
                .into(),
            );
        }
        review::Placement::Line {
            path,
            start_line,
            end_line,
            side,
            excerpt,
            quote,
            ..
        } => {
            // The complete lines verify a location. Only the original quote belongs in the prompt.
            let preview = if super::selection_composer::is_file_selection(&comment.id) {
                Some(quote.as_deref()?.to_owned())
            } else {
                (!excerpt.is_empty()).then(|| excerpt.split('\n').take(2).collect::<Vec<_>>().join("\n"))
            };
            let side = match side { review::Side::Old => DiffSide::Deletions, review::Side::New => DiffSide::Additions };
            (path, Some((*start_line, *end_line)), Some(side), preview)
        }
        review::Placement::File { path } => (path, None, None, None),
        review::Placement::Inline { .. } | review::Placement::Reply { .. } => return None,
    };
    Some(
        FileComment {
            path: path.clone(),
            lines,
            side,
            end_side: None,
            comment: comment.body.clone(),
            preview,
            id: Some(comment.id.clone()),
            origin: Some(CommentOrigin::Review),
        }
        .into(),
    )
}

/// Only a user action attaches a card. Journal replay and storage reload never come here.
pub(crate) fn attach(app: &mut App, comment: &review::Comment) {
    if let review::Snapshot::Local { local: owner } = &comment.snapshot
        && comment.author == review::Author::User
        && app.active_session_id() == Some(&owner.session)
        && local::owner(app, &owner.session).as_ref() == Some(owner)
        && app
            .kernel
            .slots
            .get(&LINE_COMMENTS)
            .reviews
            .get(&comment.id)
            .is_none()
        && let Some(card) = card(comment)
    {
        if let Some(quotes) = held(app, &owner.session) {
            quotes.push(card);
        } else {
            app.kernel.slots.get_mut(&QUOTE).push(card);
        }
    }
}

/// Like packages/desktop/features/annotations/src/line_comments/cards.rs, attach
/// only to the active session's composer. Discuss also accepts agent findings.
pub(crate) fn attach_existing(app: &mut App, id: &str, tx: &mut rune::Tx) {
    attach_to_draft(app, id, true, tx);
}

pub(crate) fn attach_to_draft(app: &mut App, id: &str, focus: bool, tx: &mut rune::Tx) {
    let Some(sid) = app.quote_session() else { return };
    if crate::quote::selection::draft_key(app).is_none() {
        return;
    }
    let Some(comment) = app.kernel.slots.get(&LINE_COMMENTS).reviews.get(id) else { return };
    if comment.resolution != review::Resolution::Open
        || !comment.snapshot.belongs_to(crate::servers::runtime::active(app).scope().as_str(), sid)
    {
        return;
    }
    let attachment = match &comment.snapshot {
        review::Snapshot::Local { .. } => owned(app, sid, id).and_then(card),
        review::Snapshot::Hosted { .. } => super::review_send::hosted_note(comment).map(Into::into),
    };
    let Some(attachment) = attachment else { return };
    let matches = |c: &PromptComment| match c {
        PromptComment::Note(note) => note.review_comment_id.as_deref() == Some(id),
        _ => id_of(c) == Some(id),
    };
    if let Some(quotes) = held_active(app) {
        if let Some(current) = quotes.iter_mut().find(|q| matches(q)) {
            *current = attachment;
        } else {
            quotes.push(attachment);
        }
    } else {
        if let Some(current) = app.quotes_mut().items.iter_mut().find(|q| matches(&q.comment)) {
            // Hosted comments may have been edited since a failed send.
            if matches!(attachment, PromptComment::Note(_)) {
                current.comment = attachment;
            }
        } else {
            app.quotes_mut().push(attachment);
            crate::plugin_host::services::composer_state::on_composer_edit(app);
        }
        if focus { app.focus_composer(tx); }
    }
    tx.instant();
}

// packages/desktop/features/inbox/src/queue/edit.rs restores the ordinary
// draft on cancel and confirm. Only the queued prompt occupies QUOTE meanwhile.
fn held<'a>(app: &'a mut App, sid: &str) -> Option<&'a mut Vec<PromptComment>> {
    app.queue_ops().get(sid)?.edit()?;
    match &mut app.queue_ops_mut().get_mut(sid)?.state {
        State::Editing { edit } | State::EditingWhileMutating { edit, .. } => {
            Some(&mut edit.stash.quotes)
        }
        _ => None,
    }
}

fn held_active(app: &mut App) -> Option<&mut Vec<PromptComment>> {
    let sid = app.active_session_id()?.to_owned();
    held(app, &sid)
}

pub(super) fn stash(app: &mut App, sid: &str, key: u64) {
    if app.queue_ops().get(sid).and_then(|q| q.edit()).is_none() {
        return;
    }
    let items = &app.kernel.slots.get(&QUOTE).items;
    if let Some(i) = items.iter().position(|q| q.key == key) {
        let card = app.kernel.slots.get_mut(&QUOTE).items.remove(i);
        if let Some(quotes) = held(app, sid) {
            if let Some(id) = id_of(&card.comment)
                && let Some(previous) = quotes.iter_mut().find(|q| id_of(q) == Some(id))
            {
                *previous = card.comment;
            } else {
                quotes.push(card.comment);
            }
        } else {
            app.kernel.slots.get_mut(&QUOTE).items.insert(i, card);
        }
    }
}

fn id_of(c: &PromptComment) -> Option<&str> {
    match c {
        PromptComment::File(f) => f.id.as_deref(),
        PromptComment::Note(n) if n.origin == "local-review" => n.review_comment_id.as_deref(),
        _ => None,
    }
}

pub(super) fn detach(app: &mut App, owner: &review::LocalOwner, id: &str) {
    use opencode_kit::servers::{ServerKey, ServerScope, TabKey};

    let server = if owner.server == ServerScope::LOCAL {
        ServerKey::sidecar()
    } else {
        ServerKey::new(&owner.server)
    };
    if crate::servers::runtime::active(app) == &server
        && let Some(quotes) = held(app, &owner.session)
    {
        quotes.retain(|q| id_of(q) != Some(id));
    }
    let key = TabKey::session(server, &owner.session).composer_key();
    if app.composer_holds(&key) {
        let Some(card) = app
            .kernel
            .slots
            .get(&QUOTE)
            .items
            .iter()
            .find(|q| id_of(&q.comment) == Some(id))
            .map(|q| q.key)
        else {
            return;
        };
        app.kernel.slots.get_mut(&QUOTE).remove(card);
        if app.kernel.slots.get(&LINE_COMMENTS).active_card.as_ref().is_some_and(|(server, key)| *key == card && crate::servers::runtime::same_peer_key(server, crate::servers::runtime::active(app))) {
            app.kernel.slots.get_mut(&LINE_COMMENTS).active_card = None;
        }
        crate::plugin_host::services::composer_state::on_composer_edit(app);
        return;
    }
    let r = app.kernel.slots.get(&crate::restore::RESTORE);
    if let Some(parked) = r.parked.get(&key)
        && parked.quotes.iter().any(|q| id_of(q) == Some(id))
    {
        let mut parked = parked.clone();
        parked.quotes.retain(|q| id_of(q) != Some(id));
        let text = r.draft_text_owned(&key).unwrap_or_default();
        app.park_draft(key, text, parked);
    }
}

fn set_body(comment: &mut PromptComment, body: String) {
    match comment {
        PromptComment::File(f) => f.comment = body,
        PromptComment::Note(n) => n.comment = body,
        PromptComment::Quote(_) => {}
    }
}

pub(super) fn owned<'a>(app: &'a App, sid: &str, id: &str) -> Option<&'a review::Comment> {
    let c = app.kernel.slots.get(&LINE_COMMENTS).reviews.get(id)?;
    let review::Snapshot::Local { local: owner } = &c.snapshot else {
        return None;
    };
    (local::owner(app, sid).as_ref() == Some(owner)).then_some(c)
}

pub(crate) fn edit(app: &mut App, sid: &str, id: &str, body: &str, send: bool) -> Option<u64> {
    owned(app, sid, id)?;
    app.kernel
        .slots
        .get_mut(&LINE_COMMENTS)
        .reviews
        .edit(id, body.into());
    if app.active_session_id() != Some(sid) {
        return None;
    }
    if let Some(quotes) = held(app, sid)
        && let Some(i) = quotes.iter().position(|q| id_of(q) == Some(id))
    {
        set_body(&mut quotes[i], body.into());
        if !send {
            return None;
        }
        let card = quotes.remove(i);
        return Some(app.kernel.slots.get_mut(&QUOTE).push(card));
    }
    let quotes = app.kernel.slots.get_mut(&QUOTE);
    if let Some(q) = quotes
        .items
        .iter_mut()
        .find(|q| id_of(&q.comment) == Some(id))
    {
        set_body(&mut q.comment, body.to_owned());
        return Some(q.key);
    }
    if !send {
        return None;
    }
    let card = card(owned(app, sid, id)?)?;
    Some(app.kernel.slots.get_mut(&QUOTE).push(card))
}

/// The selected revision can differ from the current file, especially on the old side.
pub(crate) fn source<'a>(app: &'a App, f: &'a FileComment) -> Option<&'a str> {
    if let Some(text) = opencode_feature_annotations::selection_composer::file_excerpt(f) {
        return Some(text);
    }
    let c = owned(app, app.active_session_id()?, f.id.as_deref()?)?;
    match &c.placement {
        review::Placement::Line { excerpt, .. } if !excerpt.is_empty() => Some(excerpt),
        review::Placement::Line { .. } => Some(f.preview.as_deref().unwrap_or_default()),
        // An oversized Review selection lost its side when it fell back to
        // file placement. Never substitute working lines for a historical range.
        review::Placement::File { .. } if f.origin == Some(CommentOrigin::Review) => {
            Some(f.preview.as_deref().unwrap_or_default())
        }
        _ => None,
    }
}

fn changed_body(app: &App, comment: &PromptComment) -> Option<String> {
    let c = owned(app, app.active_session_id()?, id_of(comment)?)?;
    (c.author == review::Author::User && comment.comment() != Some(c.body.trim()))
        .then(|| c.body.clone())
}

pub(crate) fn restore(app: &mut App, mut comment: PromptComment) {
    if let Some(id) = id_of(&comment) {
        if app
            .kernel
            .slots
            .get(&QUOTE)
            .items
            .iter()
            .any(|q| id_of(&q.comment) == Some(id))
        {
            return;
        }
        if let Some(body) = changed_body(app, &comment) {
            set_body(&mut comment, body);
        }
    }
    app.kernel.slots.get_mut(&QUOTE).push(comment);
}

pub(crate) fn restore_failed(app: &mut App, mut comment: PromptComment) {
    if let Some(id) = id_of(&comment)
        && let Some(sid) = app.active_session_id()
        && let Some(row) = owned(app, sid, id)
        && app.queue_ops().get(sid).and_then(|q| q.edit()).is_some()
    {
        let body = row.body.clone();
        if let Some(quotes) = held_active(app) {
            if !quotes.iter().any(|q| id_of(q) == Some(id)) {
                set_body(&mut comment, body);
                quotes.push(comment);
            }
            return;
        }
    }
    restore(app, comment);
}

pub(super) fn reconcile(app: &mut App) {
    if let Some(sid) = app.active_session_id()
        && let Some(edit) = app.queue_ops().get(sid).and_then(|q| q.edit())
    {
        let changed = edit.stash.quotes.iter().enumerate()
            .filter_map(|(i, q)| Some((i, changed_body(app, q)?)))
            .collect::<Vec<_>>();
        if !changed.is_empty() && let Some(quotes) = held_active(app) {
            for (i, body) in changed {
                set_body(&mut quotes[i], body);
            }
        }
    }
    let changed = app
        .kernel
        .slots
        .get(&QUOTE)
        .items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| Some((i, changed_body(app, &item.comment)?)))
        .collect::<Vec<_>>();
    for (i, body) in changed {
        set_body(&mut app.kernel.slots.get_mut(&QUOTE).items[i].comment, body);
    }
}

/// The outbox restores whole prompts only into an empty composer. A rejected
/// immediate send can also have a pre-existing draft, possibly on a different tab.
pub(crate) fn receipt(app: &mut App, message: &str, result: opencode_runtime::SendResult) {
    use opencode_kit::servers::TabKey;
    use opencode_runtime::SendResult;

    if result == SendResult::Queued {
        return;
    }
    let Some(sent) = app.unsent.get(message) else {
        return;
    };
    let Some(prompt) = &sent.prompt else { return };
    let comments = prompt
        .comments
        .iter()
        .filter_map(|comment| {
            let row = owned(app, &sent.session, id_of(comment)?)?;
            let mut card = comment.clone();
            if result == SendResult::Failed && card.comment() != Some(row.body.trim()) {
                set_body(&mut card, row.body.clone());
            }
            Some(card)
        })
        .collect::<Vec<_>>();
    if comments.is_empty() {
        return;
    }
    let sid = sent.session.clone();
    let key = TabKey::session(crate::servers::runtime::active(app).clone(), &sid).composer_key();
    let settle = |quotes: &mut Vec<PromptComment>| {
        match result {
            SendResult::Failed => {
                for comment in &comments {
                    if !quotes.iter().any(|c| id_of(c) == id_of(comment)) {
                        quotes.push(comment.clone());
                    }
                }
            }
            SendResult::Accepted => quotes.retain(|c| !comments.contains(c)),
            SendResult::Queued => {}
        }
    };
    if let Some(quotes) = held(app, &sid) {
        settle(quotes);
        if app.composer_holds(&key) {
            return;
        }
    }
    if app.composer_holds(&key) {
        match result {
            SendResult::Failed => {
                for comment in comments {
                    restore(app, comment);
                }
            }
            SendResult::Accepted => {
                if app
                    .kernel
                    .slots
                    .get(&QUOTE)
                    .items
                    .iter()
                    .any(|q| comments.contains(&q.comment))
                {
                    app.kernel
                        .slots
                        .get_mut(&QUOTE)
                        .items
                        .retain(|q| !comments.contains(&q.comment));
                }
            }
            SendResult::Queued => {}
        }
        return;
    }
    let r = app.kernel.slots.get(&crate::restore::RESTORE);
    let mut parked = r.parked.get(&key).cloned().unwrap_or_default();
    let before = parked.quotes.len();
    settle(&mut parked.quotes);
    if before != parked.quotes.len() {
        let text = r.draft_text_owned(&key).unwrap_or_default();
        app.park_draft(key, text, parked);
    }
}
