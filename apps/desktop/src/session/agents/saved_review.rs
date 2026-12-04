//! Saved-file decisions return to the MCP caller that opened the review.
use super::{STATE, command};
use crate::{
    App,
    surfaces::plan_review::{self, Decision},
};
use opencode_kit::servers::ServerKey;
use rune::Tx;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct SavedReviews {
    revisions: HashMap<String, (ServerKey, String)>,
}

/// OpenCode tool processes use the local journal too. Release the blocked
/// caller when its server ends the execution or deletes the session.
pub(crate) fn turn_finished(app: &mut App, session: &str) {
    if !super::local(app) {
        return;
    }
    let Some((server, revision)) = app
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
    if &server != crate::servers::runtime::active(app) {
        return;
    }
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
        let result = if update["result"]["changed"] == true {
            crate::status_toast::say(
                app,
                "Plan file changed",
                "Review the updated file before submitting.",
            );
            Err("Plan file changed.".into())
        } else {
            update["error"].as_str().map_or(Ok(()), |error| Err(error.to_owned()))
        };
        if let Some(server) = update["id"]["server"].as_str() {
            plan_review::complete_on(app, server.into(), session, id, result, tx);
        } else {
            plan_review::complete_on(app, ServerKey::sidecar(), session, id, result, tx);
        }
        return true;
    }
    if update["disconnected"] == true {
        for (session, (server, revision)) in
            app.kernel.slots.get(&STATE).saved_reviews.revisions.clone()
        {
            plan_review::complete_on(
                app,
                server,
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
        let server = previous
            .get(session)
            .map(|(server, _)| server.clone())
            .unwrap_or_else(ServerKey::sidecar);
        revisions.insert(session.to_owned(), (server.clone(), id.to_owned()));
        if previous.get(session).is_some_and(|(_, old)| old == id) {
            continue;
        }
        crate::session::proposed_plan::saved_review(app, &server, session);
        plan_review::present_on(
            app,
            server.clone(),
            session,
            id,
            markdown,
            move |app, session, id, decision, tx| {
                let feedback = match decision {
                    Decision::Approve => None,
                    Decision::Reject(text) => Some(text),
                };
                let request = json!({"op":"decideReview", "id":{"savedReview":id,"session":session,"server":server},
                "session":session,"revision":id,"feedback":feedback});
                if let Err(error) = command(app, request) {
                    plan_review::complete_on(app, server.clone(), session, id, Err(error), tx);
                }
            },
        );
    }
    for (session, (server, old)) in previous {
        if !revisions.contains_key(&session) {
            plan_review::dismiss_on(app, server, &session, &old, tx);
        }
    }
    app.kernel.slots.get_mut(&STATE).saved_reviews.revisions = revisions;
    true
}
