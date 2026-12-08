//! Native harness children are read-only views of events in the parent's journal.
use crate::App;
use opencode_kit::model::{Message, ModelRef, Part, SessionInfo, ToolStatus};
use serde_json::{Value, json};

pub(crate) fn projected(id: &str) -> bool {
    id.starts_with("ses_rune_child_")
}

pub(crate) fn journal(id: &str) -> Option<&str> {
    projection(id).map(|(parent, _)| parent)
}

pub(super) fn projection(id: &str) -> Option<(&str, &str)> {
    let (length, rest) = id.strip_prefix("ses_rune_child_")?.split_once('_')?;
    let (parent, call) = rest.split_at_checked(length.parse().ok()?)?;
    Some((parent, call.strip_prefix('_')?))
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
enum Child {
    #[default]
    Unbound,
    Working(usize),
    Settled(usize),
}

enum Event {
    Steer,
    Prompt,
    Finish,
    Activity,
}
struct Effect {
    turn: usize,
    open: bool,
}

impl Child {
    fn step(&mut self, event: Event) -> Option<Effect> {
        let (turn, open) = match (&*self, &event) {
            (Self::Unbound, _) => (1, true),
            (Self::Settled(n), Event::Steer | Event::Prompt)
            | (Self::Working(n), Event::Prompt) => (n + 1, true),
            (Self::Settled(_), _) | (Self::Working(_), Event::Steer) => return None,
            (Self::Working(n), _) => (*n, false),
        };
        *self = match event {
            Event::Finish => Self::Settled(turn),
            _ => Self::Working(turn),
        };
        Some(Effect { turn, open })
    }
}

pub(super) fn finish_children(s: &mut App, parent: &str, done: &Value, now: i64) {
    let Some(t) = s.transcripts.get_mut(parent) else {
        return;
    };
    let mut calls = Vec::new();
    for message in &mut t.messages {
        let Message::Assistant(reply) = message else { continue };
        reply.parts.update_each(|_, part| {
            let Part::Tool { id, name, metadata, status, .. } = part else { return false };
            if name != "subagent" { return false; }
            if metadata["sessionID"].is_string() {
                if metadata["status"] == "running" {
                    calls.push(id.clone());
                }
            } else if *status != ToolStatus::Error {
                // A successful spawn acknowledgement can precede all child activity.
                *status = ToolStatus::Error;
                let reason = if done["status"] == "interrupted" {
                    "Interrupted"
                } else {
                    done["error"].as_str().unwrap_or("Agent process exited")
                };
                *metadata = opencode_kit::model::tool_error_metadata(reason);
                metadata["status"] = "completed".into();
                return true;
            }
            false
        });
    }
    for call in calls {
        apply(s, parent, &call, done, now);
    }
}

pub(super) fn activity(s: &mut App, parent: &str, envelope: &Value, now: i64) {
    if let Some(call) = envelope["parentToolUseId"].as_str() {
        apply(s, parent, call, &envelope["event"], now);
    }
}

// Zeron's ToolCall::subagent_model accepts these spellings on spawn inputs.
// An inherited selection has no child model to display until the child reports one.
fn spawn_model(input: &Value) -> Option<ModelRef> {
    let field = |key: &str| input[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let id = ["model", "modelId", "model_id", "subagent_model"].into_iter()
        .find_map(field).filter(|id| *id != "inherit")?;
    let effort = field("reasoningEffort").or_else(|| field("reasoning_effort")).unwrap_or_default();
    Some(ModelRef { id: id.into(), variant: effort.into(), ..Default::default() })
}

fn apply(s: &mut App, parent: &str, call: &str, event: &Value, now: i64) {
    let kind = event["type"].as_str().unwrap_or_default();
    let transition = match kind {
        "steered" => Event::Steer,
        "userMessage" => Event::Prompt,
        "done" => Event::Finish,
        "sessionStarted" | "textDelta" | "reasoningDelta" | "toolCall" | "toolResult" | "error" => {
            Event::Activity
        }
        _ => return,
    };
    let child = format!("ses_rune_child_{}_{parent}_{call}", parent.len());
    let Some(transcript) = s.transcripts.get_mut(parent) else {
        return;
    };
    let Some((parts, index)) = transcript.messages.iter_mut().rev().find_map(|message| {
        let Message::Assistant(reply) = message else { return None };
        let index = reply.parts.iter().position(|part| matches!(part, Part::Tool { id, name, .. } if id == call && name == "subagent"))?;
        Some((&mut reply.parts, index))
    }) else { return };
    let Some((effect, first, title, role, model)) = parts.update(index, |part| {
        let Part::Tool { input, metadata, status, .. } = part else { return None };
        if metadata["status"] == "completed" && metadata["sessionID"].is_null() {
            return None;
        }
        let mut lifecycle: Child =
            serde_json::from_value(metadata["rune.child"].clone()).unwrap_or_default();
        let first = matches!(lifecycle, Child::Unbound);
        let Some(effect) = lifecycle.step(transition) else {
            return None;
        };
        if effect.open || kind == "done" {
            *metadata = if kind == "done" && event["status"] == "interrupted" {
                opencode_kit::model::tool_error_metadata("Interrupted")
            } else if let Some(error) = event["error"].as_str() {
                opencode_kit::model::tool_error_metadata(error)
            } else {
                json!({})
            };
            metadata["rune.child"] = json!(lifecycle);
            metadata["sessionID"] = child.clone().into();
            metadata["status"] = if kind == "done" {
                "completed"
            } else {
                "running"
            }
            .into();
            *status = if kind != "done" {
                ToolStatus::Running
            } else if event["error"].is_string()
                || matches!(event["status"].as_str(), Some("errored" | "interrupted"))
            {
                ToolStatus::Error
            } else {
                ToolStatus::Completed
            };
        }
        let title = input["description"].as_str().unwrap_or_default().to_owned();
        let role = input["subagent_type"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let model = if kind == "sessionStarted" {
            event["model"].as_str().filter(|id| !id.is_empty()).map(|id| {
                let variant = spawn_model(input).filter(|m| m.id == id).map(|m| m.variant).unwrap_or_default();
                ModelRef { id: id.into(), provider: event["harness"].as_str().unwrap_or_default().into(), variant }
            })
        } else { None }.or_else(|| first.then(|| spawn_model(input)).flatten());
        Some((effect, first, title, role, model))
    }).flatten() else { return };
    if first {
        // Replaying the parent's journal rebuilds its children from the same boundary.
        s.transcripts.remove(&child);
        if s.session(&child).is_none() {
            let from = s.session(parent).cloned().unwrap_or_default();
            s.sessions.push(SessionInfo {
                id: child.clone(),
                created: now,
                parent: Some(parent.into()),
                project: from.project,
                directory: from.directory,
                title: title.clone(),
                agent: role,
                ..Default::default()
            });
        }
    }
    if (first || model.is_some()) && let Some(info) = s.sessions.iter_mut().find(|info| info.id == child) {
        info.model = model.unwrap_or_default();
    }
    let message = format!("child_turn_{}", effect.turn);
    if effect.open {
        if let Some(info) = s.sessions.iter_mut().find(|info| info.id == child) {
            info.busy = Some(now);
            info.idle = None;
            info.updated = now;
            info.outcome = None;
        }
        s.running.insert(child.clone());
        if kind == "userMessage" || (first && kind != "steered") {
            let text = if kind == "userMessage" {
                event["text"].as_str().unwrap_or_default()
            } else {
                &title
            };
            super::timeline::apply(
                s,
                &child,
                &message,
                &json!({"type":"user","text":text}),
                now,
            );
        }
    }
    if !matches!(kind, "steered" | "userMessage") {
        super::timeline::apply(s, &child, &message, event, now);
    }
}
