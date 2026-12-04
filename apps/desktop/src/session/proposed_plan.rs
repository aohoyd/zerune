//! OpenCode completes a proposal as the built-in plan agent's final step. Observe live
//! /api events so a background session can finish its proposal without a mounted timeline.
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::pickers::Selection;
use opencode_kernel::Slot;
use opencode_kit::client::{Prompt, Ticket, TicketKind, Write};
use opencode_kit::model::ModelRef;
use opencode_kit::servers::ServerKey;
use rune::Tx;
use serde_json::Value;

use crate::App;
use crate::surfaces::plan_review::{self, Decision};

#[derive(Default)]
struct Sessions {
    turns: HashMap<(ServerKey, String), Turn>,
    inbox: HashMap<(ServerKey, String, String), bool>,
    next_receipt: u32,
    receipts: HashMap<u32, Sent>,
}

struct Sent {
    server: ServerKey,
    proposal: String,
    agent: String,
    held: Option<Arc<Selection>>,
}
static TURNS: Slot<Sessions> = Slot::new();

enum Turn {
    AwaitingStep,
    Collecting {
        step: String,
        parts: BTreeMap<u64, String>,
        model: ModelRef,
    },
    Proposed(String),
}

enum Effect {
    Show(String, String, ModelRef),
    Close(String),
}

fn step(
    turn: &mut Option<Turn>,
    ty: &str,
    data: &Value,
    owned_prompt: Option<bool>,
) -> Option<Effect> {
    let mid = data["assistantMessageID"].as_str().unwrap_or_default();
    match ty {
        _ if owned_prompt.is_some() => {
            let previous = turn.take();
            if owned_prompt == Some(true) {
                *turn = Some(Turn::AwaitingStep);
            }
            if let Some(Turn::Proposed(id)) = previous {
                return Some(Effect::Close(id));
            }
        }
        "session.step.started" if turn.is_some() => {
            if matches!(turn, Some(Turn::Proposed(_))) {
                return None;
            }
            *turn = (data["agent"] == "plan").then(|| Turn::Collecting {
                step: mid.into(),
                parts: BTreeMap::new(),
                model: ModelRef::parse(&data["model"]),
            });
        }
        "session.text.started" | "session.text.delta" | "session.text.ended" => {
            let Some(Turn::Collecting { step, parts, .. }) = turn else {
                return None;
            };
            if step != mid {
                return None;
            }
            let ordinal = data["ordinal"].as_u64().unwrap_or_default();
            if ty == "session.text.delta" {
                parts
                    .entry(ordinal)
                    .or_default()
                    .push_str(data["delta"].as_str().unwrap_or_default());
            } else if let Some(text) = data["text"].as_str() {
                parts.insert(ordinal, text.into());
            }
        }
        "session.step.failed" if matches!(turn, Some(Turn::Collecting{step,..}) if step == mid) => {
            *turn = Some(Turn::AwaitingStep);
        }
        "session.execution.succeeded" => {
            if !matches!(turn, Some(Turn::Collecting { .. })) {
                return None;
            }
            let Some(Turn::Collecting { step, parts, model }) = turn.take() else {
                return None;
            };
            let markdown = parts.into_values().collect::<Vec<_>>().join("\n");
            if step.is_empty() || markdown.trim().is_empty() {
                return None;
            }
            *turn = Some(Turn::Proposed(step.clone()));
            return Some(Effect::Show(step, markdown, model));
        }
        "session.execution.failed" | "session.execution.interrupted" | "session.deleted" => {
            if let Some(Turn::Proposed(id)) = turn.take() {
                return Some(Effect::Close(id));
            }
        }
        _ => {}
    }
    None
}

pub(super) fn observe(app: &mut App, ty: &str, data: &Value, tx: &mut Tx) {
    let Some(session) = data["sessionID"].as_str() else {
        return;
    };
    #[cfg(not(target_arch = "wasm32"))]
    if matches!(
        ty,
        "session.deleted"
            | "session.execution.failed"
            | "session.execution.interrupted"
            | "session.execution.succeeded"
    ) {
        crate::session::agents::saved_review::turn_finished(app, session);
    }
    if !matches!(
        ty,
        "session.inbox.enqueued"
            | "session.inbox.delivered"
            | "session.inbox.cancelled"
            | "session.user.message"
            | "session.prompted"
            | "session.step.started"
            | "session.step.failed"
            | "session.text.started"
            | "session.text.delta"
            | "session.text.ended"
            | "session.execution.succeeded"
            | "session.execution.failed"
            | "session.execution.interrupted"
            | "session.deleted"
    ) {
        return;
    }
    let key = (
        crate::servers::runtime::active(app).clone(),
        session.to_owned(),
    );
    let state = app.kernel.slots.try_get(&TURNS);
    let active = state.is_some_and(|s| s.turns.contains_key(&key));
    let owned_prompt = if ty.starts_with("session.inbox.") {
        let Some(id) = data["inboxID"].as_str() else {
            return;
        };
        let delivery = (key.0.clone(), key.1.clone(), id.to_owned());
        if ty == "session.inbox.enqueued" {
            if data["item"]["type"] == "user" {
                let owned = data["item"]["payload"]["metadata"]["runePlanReview"] == true;
                if active || owned {
                    app.kernel
                        .slots
                        .get_or_default(&TURNS)
                        .inbox
                        .insert(delivery, owned);
                }
            }
            return;
        }
        let Some(owned) = state.and_then(|s| s.inbox.get(&delivery)).copied() else {
            return;
        };
        app.kernel.slots.get_mut(&TURNS).inbox.remove(&delivery);
        if ty == "session.inbox.cancelled" {
            return;
        }
        Some(owned)
    } else if matches!(ty, "session.user.message" | "session.prompted") {
        Some(data["metadata"]["runePlanReview"] == true)
    } else {
        None
    };
    if (!active && owned_prompt != Some(true))
        || (owned_prompt == Some(true) && app.session(session).is_some_and(|s| s.parent.is_some()))
    {
        return;
    }
    let sessions = app.kernel.slots.get_or_default(&TURNS);
    let mut turn = sessions.turns.remove(&key);
    let effect = step(&mut turn, ty, data, owned_prompt);
    if let Some(turn) = turn {
        sessions.turns.insert(key, turn);
    }
    match effect {
        Some(Effect::Show(id, markdown, model)) => plan_review::present(
            app,
            session,
            &id,
            &markdown,
            move |app, session, id, decision, tx| submit(app, session, id, decision, &model, tx),
        ),
        Some(Effect::Close(id)) => plan_review::dismiss(app, session, &id, tx),
        None => {}
    }
}

/// A saved-plan command owns its turn's review. Its eventual text presents the next
/// planning choices, so it must not open another review on execution completion.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn saved_review(app: &mut App, server: &ServerKey, session: &str) {
    let key = (server.clone(), session.to_owned());
    if let Some(state) = app.kernel.slots.try_get_mut(&TURNS) {
        state.turns.remove(&key);
    }
}

fn submit(
    app: &mut App,
    session: &str,
    id: &str,
    decision: Decision,
    step_model: &ModelRef,
    tx: &mut Tx,
) {
    // Match packages/app/src/composer/submit.ts applySelection: switch the agent before
    // delivering the review. The typed composer draft belongs to the user throughout.
    let (agent, text) = match decision {
        Decision::Approve => ("build", "Implement the plan.".to_owned()),
        Decision::Reject(text) => ("plan", text),
    };
    let session_model = app
        .session(session)
        .and_then(|s| s.model.as_deref())
        .filter(|m| !m.id.is_empty());
    let model = session_model
        .or_else(|| (!step_model.id.is_empty()).then_some(step_model))
        .cloned();
    // packages/core/src/session/inbox.ts reconciles retries against the original admission.
    // The following id is stable across windows and sorts after its source assistant step.
    let prompt = Prompt {
        id: Some(format!("{id}_review")),
        model,
        text,
        agent: Some(agent.into()),
        rune_plan_review: agent == "plan",
        ..Default::default()
    };
    let write = app.send_write(session, prompt);
    let server = crate::servers::runtime::active(app).clone();
    let state = app.kernel.slots.get_or_default(&TURNS);
    state.next_receipt = state.next_receipt.wrapping_add(1);
    let attempt = state.next_receipt;
    let ticket = Ticket {
        kind: TicketKind::PlanReview,
        session: session.into(),
        attempt,
    };
    let held = app
        .composer_ext
        .pickers
        .selections
        .submitted(session, Some("plan"), None);
    if app.write(Write::Tracked {
        ticket,
        write: Box::new(write),
    }) {
        app.kernel.slots.get_mut(&TURNS).receipts.insert(
            attempt,
            Sent {
                server,
                proposal: id.into(),
                agent: agent.into(),
                held,
            },
        );
    } else {
        plan_review::complete(
            app,
            session,
            id,
            Err("Could not send the plan decision.".into()),
            tx,
        );
    }
}

pub(super) fn settled(
    app: &mut App,
    session: &str,
    attempt: u32,
    result: Result<(), String>,
    tx: &mut Tx,
) {
    let Some(sent) = app
        .kernel
        .slots
        .try_get_mut(&TURNS)
        .and_then(|state| state.receipts.remove(&attempt))
    else {
        return;
    };
    if result.is_ok() {
        if let Some(pick) = sent.held
            && app.composer_ext.pickers.selections.admitted(session, &pick)
        {
            crate::pickers::saved::save(app, session);
        }
        if let Some(info) = app.sessions.iter_mut().find(|info| info.id == session) {
            info.agent = opencode_kit::model::intern_agent_opt(&sent.agent);
        }
    }
    plan_review::complete_on(app, sent.server, session, &sent.proposal, result, tx);
}
