//! Draft-owned diff context. Like packages/app/src/composer/request.ts the draft owns its
//! context cards and the submitted prompt owns a snapshot. Here the snapshot includes both
//! sides of the selected patch, which a working-file attachment cannot represent.
use crate::{
    App,
    plugin_host::native::diff::companion::{self, Descriptor},
};
use opencode_kit::{
    model::{NoteComment, PromptComment},
    quote::{ReviewSelectionDraft, ReviewSelectionPhase},
};
use rune::Tx;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod turn;

const ORIGIN: &str = "review-selection";

pub(crate) fn selected(app: &mut App, sid: &str, selection: Option<Descriptor>, tx: &mut Tx) {
    // Use the same server-scoped draft owner as a line comment. A bare
    // session ID misses restored drafts (including a newly opened Review).
    if app.active_session_id() != Some(sid) || crate::quote::selection::draft_key(app).is_none() {
        return;
    }
    let note = selection.map(|d| {
        let label = d.label();
        let path = d.path.clone();
        let location = serde_json::to_value(d).expect("serializable diff selection");
        NoteComment {
            review_draft: Some(Box::new(ReviewSelectionDraft {
                gesture: opencode_kit::client::message_id(),
                location,
                phase: ReviewSelectionPhase::Preview,
            })),
            origin: ORIGIN.into(),
            subject: label.clone(),
            label,
            subtitle: Some("Review selection".into()),
            icon: Some("diff".into()),
            href: Some(path),
            ..Default::default()
        }
    });
    let quotes = app.kernel.slots.get_mut(&crate::quote::QUOTE);
    quotes
        .items
        .retain(|p| !p.comment.note().is_some_and(|n| n.review_draft.is_some()));
    if let Some(note) = note {
        quotes.push(note);
    }
    tx.instant();
}

/// Freeze only the outgoing copy. A failed enqueue leaves the live card, and sidecar
/// acknowledgments compare the original gesture token even if the user reselected meanwhile.
pub(crate) fn freeze(app: &mut App, comments: &mut [PromptComment]) -> bool {
    for c in comments {
        let PromptComment::Note(note) = c else {
            continue;
        };
        let Some(draft) = note.review_draft.take() else {
            continue;
        };
        let capture = match draft.phase {
            ReviewSelectionPhase::Preview => app
                .active_session_id()
                .zip(serde_json::from_value::<Descriptor>(draft.location).ok())
                .ok_or_else(|| "The selected comparison is unavailable.".to_string())
                .and_then(|(sid, d)| companion::capture(app, sid, &d)),
            ReviewSelectionPhase::NeedsReselection => {
                Err("Reselect the lines in Review or remove this attachment.".into())
            }
        };
        match capture {
            Ok(text) => {
                note.href = None;
                note.subject = text;
            }
            Err(reason) if reason == companion::READING => {
                crate::status_toast::say(app,"Review selection",reason);
                return false;
            }
            Err(reason) => {
                let quotes = app.kernel.slots.get_mut(&crate::quote::QUOTE);
                for q in &mut quotes.items {
                    if let PromptComment::Note(original) = &mut q.comment
                        && let Some(live) = &mut original.review_draft
                        && live.gesture == draft.gesture
                    {
                        live.phase = ReviewSelectionPhase::NeedsReselection;
                        original.subtitle = Some("Reselect in Review or remove".into());
                        break;
                    }
                }
                crate::status_toast::say(app, "Review selection needs attention", reason);
                return false;
            }
        }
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
