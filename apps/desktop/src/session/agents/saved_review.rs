//! Saved-file decisions return to the MCP caller that opened the review.
use super::{STATE, command};
use crate::{
    App,
    surfaces::plan_review::{self, Decision},
};
use rune::Tx;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct SavedReviews {
    revisions: HashMap<String, String>,
}

/// OpenCode tool processes use the local journal too. Release the blocked
/// caller when its server ends the execution or deletes the session.
pub(crate) fn turn_finished(app: &mut App, session: &str) {
    if !super::local(app) {
        return;
    }
    let Some(revision) = app
        .kernel
        .slots
        .get(&STATE)
        .saved_reviews
        .revisions
        .get(session)
        .cloned()
    else {
        return;
    };
    if let Err(error) = command(
        app,
        json!({"op":"cancelReview", "id":"cancelReview", "session":session, "revision":revision}),
    ) {
        crate::status_toast::fail(app, "Could not close the plan review", error);
    }
}

pub(super) fn receive(app: &mut App, update: &Value, tx: &mut Tx) -> bool {
    if let Some(id) = update["id"]["savedReview"].as_str() {
        let session = update["id"]["session"].as_str().unwrap_or_default();
        let result = update["error"]
            .as_str()
            .map_or(Ok(()), |error| Err(error.to_owned()));
        if update["result"]["changed"] == true {
            crate::status_toast::say(
                app,
                "Plan file changed",
                "Review the updated file before submitting.",
            );
        }
        plan_review::complete(app, session, id, result, tx);
        return true;
    }
    if update["disconnected"] == true {
        for (session, revision) in app.kernel.slots.get(&STATE).saved_reviews.revisions.clone() {
            plan_review::complete(
                app,
                &session,
                &revision,
                Err("Agent engine disconnected".into()),
                tx,
            );
        }
        // The connection's own recovery must also see this event.
        return false;
    }
    let Some(rows) = update["savedReviews"].as_array() else {
        return false;
    };
    let previous = std::mem::take(&mut app.kernel.slots.get_mut(&STATE).saved_reviews.revisions);
    let mut revisions = HashMap::new();
    for row in rows {
        let (Some(session), Some(id), Some(markdown)) = (
            row["session"].as_str(),
            row["revision"].as_str(),
            row["markdown"].as_str(),
        ) else {
            continue;
        };
        revisions.insert(session.to_owned(), id.to_owned());
        if previous.get(session).is_some_and(|old| old == id) {
            continue;
        }
        crate::session::proposed_plan::saved_review(app, session);
        plan_review::present(
            app,
            session,
            id,
            markdown,
            |app, session, id, decision, tx| {
                let feedback = match decision {
                    Decision::Approve => None,
                    Decision::Reject(text) => Some(text),
                };
                let request = json!({"op":"decideReview", "id":{"savedReview":id,"session":session},
                "session":session,"revision":id,"feedback":feedback});
                if let Err(error) = command(app, request) {
                    plan_review::complete(app, session, id, Err(error), tx);
                }
            },
        );
    }
    for (session, old) in previous {
        if !revisions.contains_key(&session) {
            plan_review::dismiss(app, &session, &old, tx);
        }
    }
    app.kernel.slots.get_mut(&STATE).saved_reviews.revisions = revisions;
    true
}
