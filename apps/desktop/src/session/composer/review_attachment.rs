//! A parked selection from the previous viewer cannot be revalidated by Rune Kit.
use crate::App;
use opencode_kit::model::PromptComment;
use rune::Tx;

const ORIGIN: &str = "review-selection";

pub(crate) fn freeze(app: &mut App, comments: &mut [PromptComment]) -> bool {
    if comments.iter().any(|c| c.note().is_some_and(|n| n.review_draft.is_some())) {
        crate::status_toast::say(app, "Review selection", "Remove the old review selection before sending this draft.");
        return false;
    }
    true
}

pub(crate) fn open(app: &mut App, origin: &str, path: &str, tx: &mut Tx) {
    if origin == ORIGIN
        && let Some(sid) = app.active_session_id().map(str::to_owned)
    {
        app.open_review_for_session(&sid, None, None, Some(path), None, tx);
    }
}
