//! Route a local proposal back to the exact turn or live Claude permission request.
use std::collections::HashMap;

use opencode_kit::servers::ServerKey;
use rune::Tx;
use serde_json::{Value, json};

use crate::App;
use crate::surfaces::plan_review::{self, Decision};

use super::{STATE, command};

#[derive(Clone)]
pub(super) enum Proposal {
    FollowUp { message: String },
    Gate { request: String, question: String },
}
pub(super) type Proposals = HashMap<String, Proposal>;

impl Proposal {
    fn id(&self) -> &str {
        match self {
            Self::FollowUp { message } => message,
            Self::Gate { request, .. } => request,
        }
    }

    fn send(&self, app: &mut App, session: &str, id: &str, decision: Decision, tx: &mut Tx) {
        let feedback = match decision {
            Decision::Approve => None,
            Decision::Reject(text) => Some(text),
        };
        let receipt = json!({"agentPlan":id,"session":session});
        let request = match self {
            Self::FollowUp { message } => {
                json!({"op":"decidePlan","id":receipt,"session":session,"proposal":message,"feedback":feedback})
            }
            Self::Gate { request, question } => {
                let labels = feedback.map_or_else(
                    || vec!["Approve".to_owned()],
                    |text| vec!["Request changes".into(), text],
                );
                json!({"op":"answer","id":receipt,"session":session,"request":request,"answers":[{"questionId":question,"labels":labels}]})
            }
        };
        if let Err(error) = command(app, request) {
            plan_review::complete_on(app, ServerKey::sidecar(), session, id, Err(error), tx);
        }
    }
}

pub(super) fn receive(app: &mut App, row: &Value, tx: &mut Tx) -> bool {
    if row["disconnected"] == true {
        let sessions: Vec<_> = app
            .kernel
            .slots
            .get(&STATE)
            .proposals
            .iter()
            .map(|(session, p)| (session.clone(), p.id().to_owned()))
            .collect();
        for (session, id) in sessions {
            plan_review::complete_on(
                app,
                ServerKey::sidecar(),
                &session,
                &id,
                Err("Agent engine disconnected.".into()),
                tx,
            );
        }
        return false;
    }
    let Some(id) = row["id"]["agentPlan"].as_str() else {
        return false;
    };
    let session = row["id"]["session"].as_str().unwrap_or_default();
    plan_review::complete_on(
        app,
        ServerKey::sidecar(),
        session,
        id,
        row["error"].as_str().map_or(Ok(()), |err| Err(err.into())),
        tx,
    );
    true
}

pub(super) fn journal(app: &mut App, session: &str, row: &Value, tx: &mut Tx) {
    let event = &row["event"];
    let message = row["message"].as_str().unwrap_or_default();
    let proposal = match event["type"].as_str() {
        Some("planGate") => {
            let (Some(request), Some(question)) =
                (event["request"].as_str(), event["questionId"].as_str())
            else {
                return;
            };
            Proposal::Gate {
                request: request.into(),
                question: question.into(),
            }
        }
        Some("planProposed") => Proposal::FollowUp {
            message: message.into(),
        },
        Some("user" | "inputResolved" | "done" | "deleted") => {
            let state = app.kernel.slots.get_mut(&STATE);
            let expired =
                state
                    .proposals
                    .get(session)
                    .is_some_and(|p| match event["type"].as_str() {
                        Some("inputResolved") => event["request"] == p.id(),
                        Some("done") => matches!(p, Proposal::Gate { .. }),
                        _ => true,
                    });
            if expired && let Some(old) = state.proposals.remove(session) {
                plan_review::dismiss_on(app, ServerKey::sidecar(), session, old.id(), tx);
            }
            if event["approvedPlan"] == true {
                app.kernel
                    .slots
                    .get_mut(&STATE)
                    .options
                    .entry(session.into())
                    .or_insert_with(|| json!({}))["plan"] = false.into();
            }
            let plan = if event["approvedPlan"] == true {
                Some(false)
            } else {
                event["options"]["plan"].as_bool()
            };
            if let Some(plan) = plan
                && let Some(mut selection) =
                    app.composer_ext.pickers.selections.get(session).cloned()
            {
                selection.agent = if plan { "plan" } else { "build" }.into();
                app.composer_ext
                    .pickers
                    .selections
                    .insert(session.into(), selection);
            }
            return;
        }
        _ => return,
    };
    let Some(markdown) = event["plan"].as_str().filter(|s| !s.trim().is_empty()) else {
        return;
    };
    let id = proposal.id().to_owned();
    app.kernel
        .slots
        .get_mut(&STATE)
        .proposals
        .insert(session.into(), proposal.clone());
    plan_review::present_on(
        app,
        ServerKey::sidecar(),
        session,
        &id,
        markdown,
        move |app, session, id, decision, tx| {
            proposal.send(app, session, id, decision, tx);
        },
    );
}
