//! Single-item submission follows packages/desktop/features/annotations/src/quote/editor.rs.
//! The selection editor owns the draft until Add or a successful handoff.

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use super::{FollowUp, QUOTE, QuoteHost, SendResult};
use crate::{App, Route, restore::RestoreHost, servers::runtime};
use opencode_feature_annotations::selection_composer::{
    self as composer, Action, Effect, Failure, OutboxWait, Owner, Receipt, State, Wait,
};
pub(super) use opencode_feature_annotations::selection_composer::{Event, Kind};
use opencode_kit::servers::ServerKey;
use opencode_ui::compact_comment::selection::{Delivery, FIELD_KEY};
use rune::{Tx, machine::Attempt};

pub(super) fn server(app: &App) -> Option<&ServerKey> {
    let Route::Session { server, .. } = &*app.route else { return None };
    let active = runtime::active(app);
    runtime::same_peer_key(server, active).then_some(active)
}

pub(crate) fn forget(app: &mut App, server: &ServerKey, sessions: Option<&[String]>) {
    let removed = |owner: &Owner| {
        runtime::same_peer_key(&owner.server, server) && sessions.is_none_or(|ids| ids.contains(&owner.session))
    };
    if app.kernel.slots.try_untracked(&QUOTE).is_some_and(|q| {
        q.composer.states().iter().any(|s| s.draft().is_some_and(|d| removed(&d.capture.owner)))
    }) {
        composer::forget(app.kernel.slots.get_mut(&QUOTE), &removed);
    }
}

pub(super) struct Policy {
    pub(super) delivery: Delivery,
    alternate: bool,
}

pub(super) fn policy(app: &App, kind: Kind) -> Policy {
    let alternate = kind == Kind::Quote;
    let delivery = if !app.quote_session_busy() {
        Delivery::Send
    } else if local(app) || (alternate != (app.quote_follow_up() == FollowUp::Queue)) {
        // The local agent's send operation always sets queueIfBusy.
        Delivery::Queue
    } else {
        Delivery::Steer
    };
    Policy { delivery, alternate }
}

fn local(app: &App) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    { app.quote_session().is_some_and(|id| crate::session::agents::owns(app, id)) }
    #[cfg(target_arch = "wasm32")]
    { let _ = app; false }
}

pub(super) fn dispatch(app: &mut App, event: Event<'_>, tx: &mut Tx) -> bool {
    let action = match &event {
        Event::Activate { capture, action, .. } => {
            if server(app) != Some(&capture.owner.server)
                || app.quote_session() != Some(&capture.owner.session)
                || !composer::can_offer(app)
            {
                return false;
            }
            Some(*action)
        }
        _ if composer::visible(app).is_none() => return false,
        Event::Act(action) => Some(*action),
        Event::Edited | Event::Dismiss | Event::Discard => None,
        Event::Dispatched { .. } | Event::Settled { .. } => return false,
    };
    let event = if matches!(action, Some(Action::Add)) {
        match composer::save_review(app) {
            composer::Submit::Saved => Event::Discard,
            composer::Submit::Unavailable => {
                crate::status_toast::fail(app, opencode_i18n::t!("rune.selection.save"),
                    opencode_i18n::t!("rune.selection.unavailable"));
                return false;
            }
            composer::Submit::Attach if draft_key(app).is_none() => return false,
            composer::Submit::Attach => event,
        }
    } else { event };
    let attach_from_review = matches!(&event, Event::Activate { capture, action: Action::Add, .. }
        if capture.source.is_review());
    let return_to_review = matches!(event, Event::Discard | Event::Dismiss)
        && tx.focused() == Some(FIELD_KEY)
        && composer::visible(app).is_some_and(|d| d.capture.source.is_review());
    let effect = composer::route(app, event);
    match effect {
        Effect::None => return false,
        Effect::Full => {
            crate::status_toast::say(app, opencode_i18n::t!("rune.selection.full"), "");
            return false;
        }
        Effect::TooLong => {
            crate::status_toast::say(app, opencode_i18n::t!("session.quote.tooLong"), "");
            return false;
        }
        Effect::NoExcerpt => {
            crate::status_toast::fail(app, opencode_i18n::t!("rune.selection.add"),
                opencode_i18n::t!("rune.selection.noExcerpt"));
            return false;
        }
        Effect::Focus => {
            app.set_composer_focused(false);
            tx.focus(FIELD_KEY, tx.by_keys());
        }
        Effect::Add(draft) => {
            if let composer::Source::Review(composer::ReviewContext::FollowUp(id)) = &draft.capture.source {
                // Empty Enter collects the existing comment with its file and range.
                if !opencode_feature_annotations::line_comments::collect_draft(app, &draft.capture.owner.session, id, tx) {
                    crate::line_comments::local::attach_to_draft(app, id, false, tx);
                }
            } else {
                draft.attach(app, tx);
            }
            crate::plugin_host::services::composer_state::on_composer_edit(app);
            tx.clear_text_selection();
            tx.follow_edge();
            if !attach_from_review && app.auto_focus_composer(tx) {
                app.focus_composer(tx);
            }
        }
        Effect::Send(attempt) => {
            tx.clear_text_selection();
            send(app, attempt, tx);
        }
        Effect::Closed => {
            tx.clear_text_selection();
            // The diff handles keys without a focused child. Otherwise Rune
            // restores the first tab stop in the panel when the field unmounts.
            if return_to_review { tx.blur(); }
        }
        Effect::Redraw => {}
    }
    true
}

pub(crate) fn draft_key(app: &App) -> Option<String> {
    if app.opening.is_some() || crate::location_missing::replaces_composer(app) {
        return None;
    }
    // Restore and stories use the server-scoped TabKey, including before the
    // first draft has been shown. Legacy shown drafts still use a session id.
    let key = RestoreHost::route(app).draft_key()?;
    if app.composer_holds(&key) { return Some(key); }
    let session = app.quote_session()?;
    (app.composer_holds(session) && crate::queue::owns_session_draft(app, session)).then(|| session.to_owned())
}

fn can_send(app: &App, owner: &Owner) -> bool {
    let Some(key) = draft_key(app) else { return false };
    app.can_send_comment()
        && !app.has_pending_draft_blobs()
        && !app.kernel.slots.untracked(&crate::restore::RESTORE).has_pending_draft_blobs(&key)
        && !app.composer_ext.attach.has_pending_reads_for(&owner.server, Some(&key))
        && !app.composer_ext.attach.has_pending_uploads_for(&owner.server, Some(&key))
}

fn send(app: &mut App, attempt: Attempt, tx: &mut Tx) {
    let Some(draft) = composer::visible(app) else { return };
    let owner = draft.capture.owner.clone();
    if !can_send(app, &owner) {
        settle(app, &owner, attempt, Err(Failure::Unavailable));
        return;
    }
    let route = policy(app, draft.capture.source.kind());
    let agent = local(app);
    let item = draft.prompt();
    let key = app.quotes_mut().push(item);
    // App::send_comment restores the original cards before returning. The temporary
    // key must leave synchronously, including when a model or upload blocks sending.
    let outcome = app.send_comment(key, route.alternate, Some(FIELD_KEY), tx);
    app.quotes_mut().remove(key);
    match outcome {
        None => settle(app, &owner, attempt, Err(Failure::Rejected)),
        Some(None) => settle(app, &owner, attempt, Ok(())),
        Some(Some(_)) if app.fixture_run.stage.is_some() || matches!(*app.source, crate::Source::Fixture) => {
            // A simulated busy send creates an inbox id but has no writer to acknowledge it.
            settle(app, &owner, attempt, Ok(()));
        }
        Some(Some(prompt)) if agent => {
            let _receipt = composer::route(app, Event::Dispatched { attempt, wait: Wait::Local(prompt) });
        }
        Some(Some(prompt)) => {
            if let Some(result) = app.send_result(&prompt) {
                settle(app, &owner, attempt, outcome_of(result));
                if result == SendResult::Failed {
                    app.delete_failed_quote_prompt(&prompt);
                }
            } else {
                let wait = Arc::new(OutboxWait { owner, attempt, prompt, window: app.window.id.clone() });
                OUTBOX.with_borrow_mut(|entries| {
                    entries.retain(|entry| entry.strong_count() > 0);
                    entries.push(Arc::downgrade(&wait));
                });
                let _receipt = composer::route(app, Event::Dispatched { attempt, wait: Wait::Outbox(wait) });
            }
        }
    }
}

fn settle(app: &mut App, owner: &Owner, attempt: Attempt, result: Result<(), Failure>) {
    let _outcome = composer::route(app, Event::Settled { owner, attempt, result });
}

/// Only true inside the synchronous single-item send, never during the wait for its receipt.
pub(crate) fn dispatching(app: &App) -> bool {
    app.kernel.slots.try_untracked(&QUOTE).is_some_and(|q| {
        q.composer.states().iter().any(|s| matches!(s, State::Sending { receipt: Receipt::Dispatching, .. }))
    })
}

// Any window can advance the shared outbox first. Only the sending editor
// keeps its subscription alive, including while its server is parked.
thread_local! {
    static OUTBOX: RefCell<Vec<Weak<OutboxWait>>> = const { RefCell::new(Vec::new()) };
}

fn matches_wait(app: &App, session: &str, id: &str, w: &OutboxWait) -> bool {
    w.prompt == id && w.owner.session == session
        && runtime::same_peer_key(&w.owner.server, app.checkout.active_untracked())
}

pub(crate) fn handles_rejection(app: &App, id: &str) -> bool {
    let Some(sent) = rune::Tracked::untracked(&app.unsent).get(id) else { return false };
    OUTBOX.with_borrow(|entries| {
        entries.iter().filter_map(Weak::upgrade).any(|w| matches_wait(app, &sent.session, id, &w))
    })
}

pub(crate) fn removed(app: &mut App, session: &str, id: &str) {
    if let Some(wait) = take_wait(app, session, id) {
        deliver(app, wait, Ok(()));
    }
}

pub(crate) fn outbox_receipt(app: &mut App, id: &str, result: SendResult) -> bool {
    // Take the subscription before failure cleanup re-enters through removed().
    let Some(sent) = rune::Tracked::untracked(&app.unsent).get(id) else { return false };
    let Some(wait) = take_wait(app, &sent.session, id) else { return false };
    if !deliver(app, wait, outcome_of(result)) { return false; }
    if result == SendResult::Failed {
        app.delete_failed_quote_prompt(id);
    }
    true
}

fn take_wait(app: &App, session: &str, id: &str) -> Option<Arc<OutboxWait>> {
    OUTBOX.with_borrow_mut(|entries| {
        let i = entries.iter().position(|entry| entry.upgrade().is_some_and(|w| matches_wait(app, session, id, &w)))?;
        entries.swap_remove(i).upgrade()
    })
}

fn deliver(app: &mut App, wait: Arc<OutboxWait>, result: Result<(), Failure>) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if app.window.id != wait.window {
        let Some(window) = crate::windows::app_handle_of(&wait.window) else { return false };
        let target = Arc::downgrade(&wait);
        window.update_if(move |app, _| {
            let Some(wait) = target.upgrade() else { return false };
            settle(app, &wait.owner, wait.attempt, result);
            true
        });
        return true;
    }
    settle(app, &wait.owner, wait.attempt, result);
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn receipt(app: &mut App, session: &str, id: &str, result: SendResult) -> bool {
    let Some(quotes) = app.kernel.slots.try_untracked(&QUOTE) else { return false };
    let Some((owner, attempt)) = quotes.composer.states().iter().find_map(|s| {
        let (owner, attempt) = s.local_receipt(id)?;
        (owner.session == session && runtime::same_peer_key(&owner.server, app.checkout.active_untracked()))
            .then(|| (owner.clone(), attempt))
    }) else { return false };
    settle(app, &owner, attempt, outcome_of(result));
    true
}

fn outcome_of(result: SendResult) -> Result<(), Failure> {
    match result {
        SendResult::Accepted | SendResult::Queued => Ok(()),
        SendResult::Failed => Err(Failure::Rejected),
    }
}
