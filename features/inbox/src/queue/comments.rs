//! A queue edit can own the displayed question and its attached cards separately.
//! Hosts opt in via QueueHost. Other embedders retain the original wire text.
use super::{
    QueueHost, Removed,
    edit::Draft,
    machine::{EditOp, Effect, Queue},
};
use opencode_kit::model::{self, PromptComment};
use rune::machine::Effects;

pub(super) fn load(host: &dyn QueueHost, id: &str) -> Vec<PromptComment> {
    let comments = model::user_comments(id);
    if host.edits_comments(&comments) {
        comments.to_vec()
    } else {
        Vec::new()
    }
}

pub(super) fn prepare(
    host: &dyn QueueHost,
    session: &str,
    payload: &mut serde_json::Value,
    mut draft: Draft,
) -> Draft {
    if host
        .queue_ops()
        .get(session)
        .and_then(Queue::edit)
        .is_some_and(|e| !e.loaded.quotes.is_empty())
    {
        // The editor owns every card. Reusing the original suffix here can
        // put a removed quote back into the text sent to the model.
        payload["text"] = serde_json::Value::Null;
    } else if !host.edits_comments(&draft.quotes) {
        draft.quotes.clear();
    }
    draft
}

/// If delivery overtook an edit, only newly added or edited cards remain unsent.
pub(super) fn merge(stash: &mut Draft, current: Vec<PromptComment>, delivered: &[PromptComment]) {
    for quote in current {
        if !delivered.contains(&quote) && !stash.quotes.contains(&quote) {
            stash.quotes.push(quote);
        }
    }
}

pub(super) fn failed(effects: &mut Effects<Effect>, prompt: Draft) {
    if !prompt.quotes.is_empty() {
        effects.push(Effect::RestoreEditComments(prompt.quotes));
    }
    effects.push(Effect::Merge {
        text: prompt.entry.text,
        files: prompt.files,
        paths: prompt.paths,
    });
}

pub(super) fn replaces(host: &dyn QueueHost, edit: &EditOp) -> bool {
    host.edits_comments(&edit.prompt.quotes)
        || host.edits_comments(&model::user_comments(&edit.original))
}

pub(super) fn steered(host: &dyn QueueHost, edit: &EditOp) -> Vec<PromptComment> {
    let original = model::user_comments(&edit.original);
    if host.edits_comments(&edit.prompt.quotes) || host.edits_comments(&original) {
        edit.prompt.quotes.clone()
    } else {
        original.to_vec()
    }
}

fn removed_comments(host: &dyn QueueHost, removed: &Removed) -> Option<Vec<PromptComment>> {
    let (_, comments) =
        opencode_kit::quote::parse_metadata(&removed.payload.as_ref()?["metadata"])?;
    host.edits_comments(&comments).then_some(comments)
}

pub(super) fn requeue(host: &dyn QueueHost, id: &str, removed: &Removed) {
    if let Some(comments) = removed_comments(host, removed) {
        model::set_user_comments(id, comments);
    }
}

pub(super) fn restore(host: &mut dyn QueueHost, session: &str, removed: &Removed) {
    if let Some(comments) = removed_comments(host, removed) {
        host.restore_edit_comments(session, comments);
    }
}
