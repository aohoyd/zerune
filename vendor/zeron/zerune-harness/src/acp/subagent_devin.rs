use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::Value;
use zerune_proto::{AgentEvent, DoneStatus};

use super::normalize::map_update_with_kinds;

#[derive(Debug)]
struct PendingSpawn {
    tool_call_id: String,
    title: String,
}

#[derive(Default)]
pub(crate) struct DevinTracker {
    pending: VecDeque<PendingSpawn>,
    bound: HashMap<String, String>,
    saw_text: HashSet<String>,
    settled: HashSet<String>,
    tool_kinds: super::normalize::ToolKinds,
}

impl DevinTracker {
    pub(crate) fn map(&mut self, update: &Value) -> Vec<AgentEvent> {
        if let Some(started) = meta(update, "cognition.ai/subagent_started") {
            let Some(agent_id) = nonempty(started, "agentId") else {
                return Vec::new();
            };
            let title = nonempty(started, "title").unwrap_or_default();
            let index = self
                .pending
                .iter()
                .position(|p| !title.is_empty() && p.title == title)
                .or((!self.pending.is_empty()).then_some(0));
            let parent = index
                .and_then(|i| self.pending.remove(i))
                .map(|p| p.tool_call_id)
                .unwrap_or_else(|| agent_id.to_owned());
            self.bound.insert(agent_id.to_owned(), parent);
            return Vec::new();
        }

        if let Some(completed) = meta(update, "cognition.ai/subagent_completed") {
            let Some(agent_id) = nonempty(completed, "agentId") else {
                return Vec::new();
            };
            if !self.settled.insert(agent_id.to_owned()) {
                return Vec::new();
            }
            let parent = self
                .bound
                .get(agent_id)
                .cloned()
                .unwrap_or_else(|| agent_id.to_owned());
            let mut events = Vec::new();
            if !self.saw_text.remove(agent_id)
                && let Some(summary) = nonempty(completed, "summary")
            {
                events.push(tag(
                    &parent,
                    AgentEvent::TextDelta {
                        text: summary.to_owned(),
                    },
                ));
            }
            let status = if completed.get("success").and_then(Value::as_bool) == Some(false) {
                DoneStatus::Errored
            } else {
                DoneStatus::Completed
            };
            events.push(tag(
                &parent,
                AgentEvent::Done {
                    status,
                    result: None,
                    error: None,
                    session_id: None,
                },
            ));
            return events;
        }

        if is_spawn(update) {
            self.remember_spawn(update);
        }

        let child_id = meta(update, "cognition.ai/subagent_context")
            .and_then(|ctx| nonempty(ctx, "parentAgentId"));
        let Some(child_id) = child_id else {
            return map_update_with_kinds(update, &mut self.tool_kinds);
        };
        if self.settled.contains(child_id) {
            return Vec::new();
        }
        let parent = self
            .bound
            .get(child_id)
            .cloned()
            .unwrap_or_else(|| child_id.to_owned());
        let events = map_update_with_kinds(update, &mut self.tool_kinds);
        if events
            .iter()
            .any(|event| matches!(event, AgentEvent::TextDelta { .. }))
        {
            self.saw_text.insert(child_id.to_owned());
        }
        events
            .into_iter()
            .map(|event| tag(&parent, event))
            .collect()
    }

    pub(crate) fn finish_open(&mut self, status: DoneStatus) -> Vec<AgentEvent> {
        let open: Vec<(String, String)> = self
            .bound
            .iter()
            .filter(|(agent_id, _)| !self.settled.contains(*agent_id))
            .map(|(agent_id, parent)| (agent_id.clone(), parent.clone()))
            .collect();
        open.into_iter()
            .map(|(agent_id, parent)| {
                self.settled.insert(agent_id);
                tag(
                    &parent,
                    AgentEvent::Done {
                        status,
                        result: None,
                        error: None,
                        session_id: None,
                    },
                )
            })
            .collect()
    }

    fn remember_spawn(&mut self, update: &Value) {
        let id = nonempty(update, "toolCallId").unwrap_or_default();
        if id.is_empty() {
            return;
        }
        if matches!(
            update.get("status").and_then(Value::as_str),
            Some("failed" | "cancelled")
        ) {
            self.pending.retain(|p| p.tool_call_id != id);
            return;
        }
        let title = update
            .get("rawInput")
            .and_then(|raw| nonempty(raw, "title"))
            .unwrap_or_default();
        match self.pending.iter_mut().find(|p| p.tool_call_id == id) {
            Some(p) if p.title.is_empty() => p.title = title.to_owned(),
            Some(_) => {}
            None => self.pending.push_back(PendingSpawn {
                tool_call_id: id.to_owned(),
                title: title.to_owned(),
            }),
        }
    }
}

fn is_spawn(update: &Value) -> bool {
    update
        .get("_meta")
        .and_then(|m| m.get("cognition.ai/inferenceToolName"))
        .and_then(Value::as_str)
        == Some("run_subagent")
}

fn meta<'a>(update: &'a Value, key: &str) -> Option<&'a Value> {
    update.get("_meta")?.get(key)
}

fn nonempty<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|s| !s.is_empty())
}

fn tag(parent: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: parent.to_owned(),
        event: Box::new(event),
    }
}
