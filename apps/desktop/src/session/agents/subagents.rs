//! Native harness children are read-only views of events in the parent's journal.
use crate::App;
use opencode_kit::model::{Message, ModelRef, Part, SessionInfo, ToolStatus, Transcript};
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) fn projected(id: &str) -> bool {
    super::ownership::journal(id).is_some()
}

pub(crate) fn journal(id: &str) -> Option<String> {
    super::ownership::journal(id)
}

/// Deleting a journal removes only its projections. Delegated chats own their journals.
pub(super) fn collect_projected(s: &App, parent: &str, out: &mut Vec<String>) {
    let rows = rune::Tracked::untracked(&s.sessions);
    let mut indices = Vec::new();
    let direct = |row: &SessionInfo| {
        if row.parent.as_deref() == Some(parent) && projected(&row.id) {
            Some(row.id.to_string())
        } else {
            None
        }
    };
    if rows.len() >= crate::session_catalog::THRESHOLD
        && s.session_index(parent).is_some()
        && s.kernel.slots.untracked(&crate::session_catalog::CATALOG).descendants_into(
            &s.sessions, parent, crate::session_cost::sessions_catalog_epochs(s), &mut indices,
        )
    {
        out.extend(indices.into_iter().filter_map(|i| direct(&rows[i])));
    } else {
        out.extend(rows.iter().filter_map(direct));
    }
}

#[derive(Clone, Copy, Default, serde::Serialize, Deserialize)]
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
    // A close applies to every outstanding spawn, including acknowledged calls
    // without a child ID in older journals.
    let mut calls = Vec::new();
    s.transcript_edits.edit(&mut s.transcripts, parent, |t| {
        t.unpack_all();
        collect_calls(t, &mut calls, done);
        (Some(0), ())
    });
    for (call, child) in calls {
        apply(s, parent, &call, &child, done, now);
    }
}

fn collect_calls(t: &mut Transcript, calls: &mut Vec<(String, String)>, done: &Value) {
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
    // A delta on a working child only edits its own transcript. Leave the
    // parent's tool and its tracked generation untouched until a transition.
    if matches!(kind, "textDelta" | "reasoningDelta")
        && let Some(t) = rune::Tracked::untracked(&s.transcripts).get(parent)
        && let Some((at, index)) = find_call(&t.messages, call)
        && let Message::Assistant(a) = &t.messages[at]
        && let Some(Part::Tool(tool)) = a.parts.get(index)
        && let Ok(Child::Working(turn)) = Child::deserialize(&tool.payload.metadata()["rune.child"])
    {
        super::timeline::apply(s, child, &format!("child_turn_{turn}"), event, now);
        return;
    }
    let projection = s.transcript_edits.edit(&mut s.transcripts, parent, |t| {
        // A background child can outlive its initiating turn. Search each
        // newly unpacked chunk once, stopping as soon as the call is found.
        let original = t.messages.len();
        let mut end = original;
        let (at, index) = loop {
            if let Some(found) = find_call(&t.messages[..end], call) { break found; }
            end = t.unpack_latest_cold();
            if end == 0 { return ((t.messages.len() != original).then_some(0), None); }
        };
        let result = t.edit_assistant_at(at, |reply| {
            reply.parts.update(index, |part| project(part, child, event, kind, transition)).flatten()
        }).flatten();
        (Some(if original == t.messages.len() { at } else { 0 }), result)
    });
    let Some(Some(Projection { effect, previous, title, role, model })) = projection else { return };
    let first = matches!(previous, Child::Unbound);
    if first {
        super::ownership::record_child(child, parent);
        // Replaying the parent's journal rebuilds its children from the same boundary.
        s.transcript_edits.edit_or_insert(&mut s.transcripts, child, |t, first| {
            if !first { *t = Transcript::new(child.into(), Vec::new()); }
            (Some(0), ())
        });
        if s.session_index(child).is_none() {
            let from = s.session(parent).cloned().unwrap_or_default();
            s.push_session(SessionInfo {
                id: child.into(),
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
    if (first || model.is_some() || effect.open) && let Some(i) = s.session_index(child) {
        s.write_session_meta_at(i, |info| {
            if first || model.is_some() {
                info.model = model.map(opencode_kit::model::intern_model);
            }
            if effect.open {
                info.busy = opencode_kit::model::OptTimestamp::some(now);
                info.idle = opencode_kit::model::OptTimestamp::NONE;
                info.updated = now;
                info.set_outcome(None);
            }
        });
    }
    let message = format!("child_turn_{}", effect.turn);
    if effect.open { s.running.insert(child.into()); }
    if kind == "userMessage" || (matches!(previous, Child::Unbound | Child::Spawned) && !matches!(kind, "steered" | "spawn")) {
        let text = if kind == "userMessage" {
            event["text"].as_str().unwrap_or_default()
        } else {
            &title
        };
        super::timeline::apply(
            s,
            child,
            &message,
            &json!({"type":"user","text":text}),
            now,
        );
    }
    if !matches!(kind, "steered" | "userMessage" | "spawn") {
        super::timeline::apply(s, child, &message, event, now);
    }
}

fn find_call(messages: &[Message], call: &str) -> Option<(usize, usize)> {
    messages.iter().enumerate().rev().find_map(|(at, message)| {
        let Message::Assistant(reply) = message else { return None };
        let index = reply.parts.iter().position(|part| matches!(part, Part::Tool(t)
            if t.id.as_ref() == call && t.name.as_str() == "subagent"))?;
        Some((at, index))
    })
}

struct Projection {
    effect: Effect,
    previous: Child,
    title: String,
    role: String,
    model: Option<ModelRef>,
}

fn project(part: &mut Part, child: &str, event: &Value, kind: &str, transition: Event) -> Option<Projection> {
    let Part::Tool(t) = part else { return None };
    let (payload, status) = (&mut t.payload, &mut t.status);
    let mut metadata = payload.metadata();
    if metadata["status"] == "completed" && metadata["sessionID"].is_null() {
        return None;
    }
    let previous = Child::deserialize(&metadata["rune.child"]).unwrap_or_default();
    let mut lifecycle = previous;
    let Some(effect) = lifecycle.step(transition) else {
        payload.update_metadata(|m| m["rune.child"] = json!(lifecycle));
        return None;
    };
    if effect.open || kind == "done" {
        metadata = if kind == "done" && event["status"] == "interrupted" {
            opencode_kit::model::tool_error_metadata("Interrupted")
        } else if let Some(error) = event["error"].as_str() {
            opencode_kit::model::tool_error_metadata(error)
        } else {
            json!({})
        };
        metadata["rune.child"] = json!(lifecycle);
        metadata["sessionID"] = child.into();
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
        payload.update_metadata(|m| *m = metadata);
    } else if matches!(previous, Child::Spawned) {
        payload.update_metadata(|m| m["rune.child"] = json!(lifecycle));
    }
    let first = matches!(previous, Child::Unbound);
    let input = if first || matches!(previous, Child::Spawned) || kind == "sessionStarted" {
        payload.input()
    } else { Value::Null };
    let title = input["description"].as_str().unwrap_or_default().to_owned();
    let role = input["subagent_type"].as_str().unwrap_or_default().to_owned();
    let model = if kind == "sessionStarted" {
        event["model"].as_str().filter(|id| !id.is_empty()).map(|id| {
            let variant = spawn_model(&input).filter(|m| m.id == id).map(|m| m.variant).unwrap_or_default();
            ModelRef { id: id.into(), provider: event["harness"].as_str().unwrap_or_default().into(), variant }
        })
    } else { None }.or_else(|| first.then(|| spawn_model(&input)).flatten());
    Some(Projection { effect, previous, title, role, model })
}
