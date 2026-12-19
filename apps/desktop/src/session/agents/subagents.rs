//! Native harness children are read-only views of events in the parent's journal.
use crate::App;
use opencode_kit::model::{Message, ModelRef, Part, SessionInfo, ToolStatus};
use serde_json::{Value, json};

pub(crate) fn projected(id: &str) -> bool {
    super::ownership::journal(id).is_some()
}

pub(crate) fn journal(id: &str) -> Option<String> {
    super::ownership::journal(id)
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
enum Child {
    #[default]
    Unbound,
    Spawned,
    BackgroundLaunch,
    Working(usize),
    Settled(usize),
}

enum Event {
    Spawn,
    BackgroundAck,
    EmptyCompletion,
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
            (Self::Unbound, Event::Spawn) => {
                *self = Self::Spawned;
                return Some(Effect { turn: 1, open: true });
            }
            (_, Event::Spawn) => return None,
            (Self::Spawned, Event::BackgroundAck) => {
                *self = Self::BackgroundLaunch;
                return None;
            }
            (_, Event::BackgroundAck) => return None,
            (Self::BackgroundLaunch, Event::EmptyCompletion) => {
                *self = Self::Working(1);
                return None;
            }
            (Self::Spawned | Self::BackgroundLaunch, _) => (1, false),
            (Self::Unbound, _) => (1, true),
            (Self::Settled(n), Event::Steer | Event::Prompt)
            | (Self::Working(n), Event::Prompt) => (n + 1, true),
            (Self::Settled(_), _) | (Self::Working(_), Event::Steer) => return None,
            (Self::Working(n), _) => (*n, false),
        };
        *self = match event {
            Event::Finish | Event::EmptyCompletion => Self::Settled(turn),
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
            let Part::Tool(t) = part else { return false };
            let (id, name, payload, status) = (&t.id, t.name.as_str(), &mut t.payload, &mut t.status);
            if name != "subagent" { return false; }
            let metadata = payload.metadata();
            if metadata["sessionID"].is_string() {
                if metadata["status"] == "running" {
                    calls.push((id.to_string(), metadata["sessionID"].as_str().unwrap().to_owned()));
                }
            } else if *status != ToolStatus::Error {
                // A successful spawn acknowledgement can precede all child activity.
                *status = ToolStatus::Error;
                let reason = if done["status"] == "interrupted" {
                    "Interrupted"
                } else {
                    done["error"].as_str().unwrap_or("Agent process exited")
                };
                let mut metadata = opencode_kit::model::tool_error_metadata(reason);
                metadata["status"] = "completed".into();
                payload.update_metadata(|m| *m = metadata);
                return true;
            }
            false
        });
    }
    for (call, child) in calls {
        apply(s, parent, &call, &child, done, now);
    }
}

pub(super) fn activity(s: &mut App, parent: &str, envelope: &Value, now: i64) {
    if let (Some(call), Some(child)) = (envelope["parentToolUseId"].as_str(), envelope["projectedSession"].as_str()) {
        apply(s, parent, call, child, &envelope["event"], now);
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

pub(super) fn apply(s: &mut App, parent: &str, call: &str, child: &str, event: &Value, now: i64) {
    let kind = event["type"].as_str().unwrap_or_default();
    let transition = match kind {
        "spawn" => Event::Spawn,
        "steered" => Event::Steer,
        "userMessage" => Event::Prompt,
        "backgroundAck" => Event::BackgroundAck,
        "done" if event["status"] == "completed" && event["result"].is_null() && event["error"].is_null() => Event::EmptyCompletion,
        "done" => Event::Finish,
        "sessionStarted" | "textDelta" | "reasoningDelta" | "toolCall" | "toolProgress" | "toolResult" | "error" => {
            Event::Activity
        }
        _ => return,
    };
    let child = child.to_owned();
    let Some(transcript) = s.transcripts.get_mut(parent) else {
        return;
    };
    let Some((parts, index)) = transcript.messages.iter_mut().rev().find_map(|message| {
        let Message::Assistant(reply) = message else { return None };
        let index = reply.parts.iter().position(|part| matches!(part, Part::Tool(t) if t.id.as_ref() == call && t.name.as_str() == "subagent"))?;
        Some((&mut reply.parts, index))
    }) else { return };
    let Some((effect, first, spawned, title, role, model)) = parts.update(index, |part| {
        let Part::Tool(t) = part else { return None };
        let (payload, status) = (&mut t.payload, &mut t.status);
        let input = &payload.input();
        let mut metadata = payload.metadata();
        if metadata["status"] == "completed" && metadata["sessionID"].is_null() {
            return None;
        }
        let mut lifecycle: Child =
            serde_json::from_value(metadata["rune.child"].clone()).unwrap_or_default();
        let first = matches!(lifecycle, Child::Unbound);
        let spawned = matches!(lifecycle, Child::Spawned);
        let Some(effect) = lifecycle.step(transition) else {
            payload.update_metadata(|m| m["rune.child"] = json!(lifecycle));
            return None;
        };
        if spawned { metadata["rune.child"] = json!(lifecycle); }
        if effect.open || kind == "done" {
            metadata = if kind == "done" && event["status"] == "interrupted" {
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
        payload.update_metadata(|m| *m = metadata);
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
        Some((effect, first, spawned, title, role, model))
    }).flatten() else { return };
    if first {
        super::ownership::record_child(&child, parent);
        // Replaying the parent's journal rebuilds its children from the same boundary.
        s.transcripts.insert(child.clone(), opencode_kit::model::Transcript::new(child.clone(), Vec::new()));
        if s.session(&child).is_none() {
            let from = s.session(parent).cloned().unwrap_or_default();
            s.sessions.push(SessionInfo {
                id: child.as_str().into(),
                created: now,
                parent: opencode_kit::model::intern_parent(&parent),
                project: from.project,
                directory: from.directory,
                title: title.clone().into(),
                agent: opencode_kit::model::intern_agent_opt(&role),
                ..Default::default()
            });
        }
    }
    if (first || model.is_some()) && let Some(info) = s.sessions.iter_mut().find(|info| info.id == child) {
        info.model = model.map(opencode_kit::model::intern_model);
    }
    let message = format!("child_turn_{}", effect.turn);
    if effect.open {
        if let Some(info) = s.sessions.iter_mut().find(|info| info.id == child) {
            info.busy = opencode_kit::model::OptTimestamp::some(now);
            info.idle = opencode_kit::model::OptTimestamp::NONE;
            info.updated = now;
            info.set_outcome(None);
        }
        s.running.insert(child.clone());
    }
    if kind == "userMessage" || ((first || spawned) && !matches!(kind, "steered" | "spawn")) {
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
    if !matches!(kind, "steered" | "userMessage" | "spawn") {
        super::timeline::apply(s, &child, &message, event, now);
    }
}
