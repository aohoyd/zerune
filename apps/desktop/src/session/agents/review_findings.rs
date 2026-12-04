//! Local coding harnesses issue MCP calls in the sidecar process. Use the same
//! checked insertion as the review plugin and return its stable comment id.
use crate::{
    App,
    line_comments::{LINE_COMMENTS, review},
    plugin_host::services::comments::reviews,
};
use rune::Tx;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Input {
    review: String,
    body: String,
    severity: review::Severity,
    placement: reviews::InputPlacement,
}

/// The bridge supplies a complete snapshot when its queue changes. Keep the latest one
/// until the persisted review bindings have landed in this window.
#[derive(Default)]
pub(super) enum Delivery {
    #[default]
    Idle,
    AwaitingStorage(Vec<Value>),
}

enum Event<'a> {
    Snapshot(&'a [Value]),
    StorageReady,
}

impl Delivery {
    fn step(&mut self, event: Event<'_>) -> Vec<Value> {
        match event {
            Event::Snapshot(rows) => {
                *self = Self::AwaitingStorage(rows.to_vec());
                Vec::new()
            }
            Event::StorageReady => match std::mem::take(self) {
                Self::AwaitingStorage(rows) => rows,
                Self::Idle => Vec::new(),
            },
        }
    }
}

pub(super) fn receive(app: &mut App, update: &Value) -> bool {
    let Some(rows) = update["reviewFindings"].as_array() else {
        return false;
    };
    app.kernel.slots.get_mut(&super::STATE).findings.step(Event::Snapshot(rows));
    true
}

pub(super) fn poll(app: &mut App, tx: &mut Tx) -> bool {
    if matches!(app.kernel.slots.get(&super::STATE).findings, Delivery::Idle)
        || !crate::line_comments::saved::loaded(app.kernel.slots.get(&LINE_COMMENTS))
    {
        return false;
    }
    let rows = app.kernel.slots.get_mut(&super::STATE).findings.step(Event::StorageReady);
    let received = !rows.is_empty();
    for row in rows {
        let (Some(sid), Some(id)) = (row["session"].as_str(), row["id"].as_str()) else {
            continue;
        };
        let store = &app.kernel.slots.get(&LINE_COMMENTS).reviews;
        if !reviews::has_binding(app, sid)
            && app.active_session_id() != Some(sid)
        {
            continue;
        }
        let answer = if store.get(id).is_some() {
            json!({"id":id})
        } else {
            let record = serde_json::from_value::<Input>(row["args"].clone())
                .map_err(|e| e.to_string())
                .and_then(|input| {
                    let label = app
                        .session(sid)
                        .map(|s| s.agent.as_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Agent");
                    let author = review::Author::Agent {
                        severity: input.severity,
                        label: label.into(),
                    };
                    reviews::make_comment(
                        app,
                        id.into(),
                        sid,
                        &input.review,
                        input.body,
                        author,
                        input.placement,
                    )
                    .map_err(str::to_owned)
                });
            match record {
                Ok(c) => {
                    reviews::apply(app, reviews::Change::Insert(c), tx);
                    json!({"id":id})
                }
                Err(e) => json!({"error":e}),
            }
        };
        if answer.get("id").is_some() {
            // The sidecar discards the journal request as soon as it receives its answer.
            // Drain the pending insert, then acknowledge from the writer after SQLite sees it.
            let super::Link::Online(link) = &app.kernel.slots.get(&super::STATE).link else { continue };
            let commands = link.commands.clone();
            let call = id.to_owned();
            reviews::confirm_saved(app, id, Box::new(move |result| {
                let answer = match result {
                    Ok(()) => answer,
                    Err(error) => json!({"error": format!("Could not save review comment: {error}")}),
                };
                let _ = commands.send((json!({"op":"answerReviewFinding","call":call,"answer":answer}), None));
            }));
            continue;
        }
        if let Err(e) = super::command(
            app,
            json!({"op":"answerReviewFinding","call":id,"answer":answer}),
        ) {
            crate::status_toast::fail(app, "Could not acknowledge review comment", e);
        }
    }
    received
}
