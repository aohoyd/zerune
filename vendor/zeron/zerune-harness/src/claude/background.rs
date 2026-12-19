use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde_json::Value;
use zerune_proto::BackgroundTask;

use super::wire::{Frame, MessageFrame, SystemFrame};

const MAX_COMMANDS: usize = 256;

#[derive(Default)]
pub(super) struct BackgroundShells {
    commands: Vec<(String, String)>,
    spawned_by: HashMap<String, String>,
    output_files: HashMap<String, PathBuf>,
    tasks_dir: Option<PathBuf>,
    listed: Vec<Listed>,
    subagent_tasks: HashSet<String>,
    last_roster: Vec<Value>,
}

struct Listed {
    id: String,
    description: Option<String>,
    since: DateTime<Utc>,
}

impl BackgroundShells {
    pub fn observe(&mut self, frame: &Frame) -> bool {
        match frame {
            Frame::Assistant(message) => {
                self.remember_commands(message);
                false
            }
            Frame::User(message) => {
                self.remember_output_files(message);
                false
            }
            Frame::System(system) => self.system(system),
            _ => false,
        }
    }

    fn remember_commands(&mut self, message: &MessageFrame) {
        for block in message.message.blocks() {
            if block.kind != "tool_use" || !matches!(block.name.as_str(), "Bash" | "Monitor") {
                continue;
            }
            let Some(command) = block.input.get("command").and_then(Value::as_str) else {
                continue;
            };
            if self.commands.len() >= MAX_COMMANDS {
                self.commands.remove(0);
            }
            self.commands
                .push((block.id.clone(), command.trim().to_owned()));
        }
    }

    fn remember_output_files(&mut self, message: &MessageFrame) {
        let Some(blocks) = message.message.content.as_array() else {
            return;
        };
        for block in blocks {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            if !self.commands.iter().any(|(tool, _)| tool == id) {
                continue;
            }
            let Some(path) = result_text(block.get("content")).and_then(|t| output_file(&t)) else {
                continue;
            };
            if let Some(dir) = path.parent() {
                self.tasks_dir = Some(dir.to_owned());
            }
            self.output_files.insert(id.to_owned(), path);
        }
    }

    fn system(&mut self, system: &SystemFrame) -> bool {
        match system.subtype.as_str() {
            "task_started" => {
                if system.owned_by_subagent
                    && let Some(task) = system.task_id.as_deref().filter(|t| !t.is_empty())
                {
                    self.subagent_tasks.insert(task.to_owned());
                }
                if let (Some(task), Some(tool)) = (
                    system.task_id.as_deref().filter(|t| !t.is_empty()),
                    system.tool_use_id.as_deref().filter(|t| !t.is_empty()),
                ) {
                    self.spawned_by.insert(task.to_owned(), tool.to_owned());
                    return self.listed.iter().any(|l| l.id == task);
                }
                false
            }
            "background_tasks_changed" => {
                self.last_roster = system.tasks.clone().unwrap_or_default();
                let now = Utc::now();
                let roster: Vec<(String, Option<String>)> = system
                    .tasks
                    .iter()
                    .flatten()
                    .filter(|task| {
                        task.get("task_type").and_then(Value::as_str) == Some("local_bash")
                    })
                    .filter_map(|task| {
                        let id = task.get("task_id").and_then(Value::as_str)?;
                        let description = task
                            .get("description")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|d| !d.is_empty())
                            .map(str::to_owned);
                        Some((id.to_owned(), description))
                    })
                    .collect();
                let before: Vec<_> = self
                    .listed
                    .iter()
                    .map(|l| (l.id.clone(), l.description.clone()))
                    .collect();
                if before == roster {
                    return false;
                }
                let mut previous: HashMap<String, DateTime<Utc>> =
                    self.listed.drain(..).map(|l| (l.id, l.since)).collect();
                self.listed = roster
                    .into_iter()
                    .map(|(id, description)| Listed {
                        since: previous.remove(&id).unwrap_or(now),
                        id,
                        description,
                    })
                    .collect();
                true
            }
            "task_notification" => {
                if let Some(task) = system.task_id.as_deref() {
                    self.subagent_tasks.remove(task);
                    if let Some(tool) = self.spawned_by.remove(task) {
                        self.commands.retain(|(id, _)| *id != tool);
                        self.output_files.remove(&tool);
                    }
                }
                false
            }
            _ => false,
        }
    }

    pub fn awaited_agents(&self) -> Vec<zerune_proto::WaitingOn> {
        self.last_roster
            .iter()
            .filter_map(|task| {
                let id = task.get("task_id").and_then(Value::as_str)?;
                let kind = match task.get("task_type").and_then(Value::as_str) {
                    Some("local_agent") => zerune_proto::WaitingKind::Agent,
                    Some("local_bash")
                        if task.get("owned_by_subagent").and_then(Value::as_bool) == Some(true)
                            || self.subagent_tasks.contains(id) =>
                    {
                        zerune_proto::WaitingKind::Process
                    }
                    _ if task.get("owned_by_subagent").and_then(Value::as_bool) == Some(true)
                        || self.subagent_tasks.contains(id) =>
                    {
                        zerune_proto::WaitingKind::Agent
                    }
                    _ => return None,
                };
                let fallback = match kind {
                    zerune_proto::WaitingKind::Process => "Background command",
                    _ => "Background agent",
                };
                let label = task
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .unwrap_or(fallback);
                Some(zerune_proto::WaitingOn::runtime(id.to_owned(), kind, label.to_owned()))
            })
            .collect()
    }

    pub fn tasks(&self) -> Vec<BackgroundTask> {
        self.listed
            .iter()
            .map(|listed| {
                let command = self
                    .spawned_by
                    .get(&listed.id)
                    .and_then(|tool| self.commands.iter().find(|(id, _)| id == tool))
                    .map(|(_, command)| command.clone())
                    .filter(|c| !c.is_empty());
                BackgroundTask {
                    id: listed.id.clone(),
                    command: command
                        .clone()
                        .or_else(|| listed.description.clone())
                        .unwrap_or_else(|| "Background command".to_owned()),
                    description: listed
                        .description
                        .clone()
                        .filter(|d| command.as_ref().is_some_and(|c| c != d)),
                    started_at: listed.since,
                }
            })
            .collect()
    }

    pub fn output_files(&self) -> Vec<(String, PathBuf)> {
        self.listed
            .iter()
            .filter_map(|listed| {
                let named = self
                    .spawned_by
                    .get(&listed.id)
                    .and_then(|tool| self.output_files.get(tool))
                    .cloned();
                let path = named.or_else(|| {
                    self.tasks_dir
                        .as_ref()
                        .map(|dir| dir.join(format!("{}.output", listed.id)))
                })?;
                Some((listed.id.clone(), path))
            })
            .collect()
    }
}

fn result_text(content: Option<&Value>) -> Option<String> {
    match content? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => Some(
            blocks
                .iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        _ => None,
    }
}

fn output_file(text: &str) -> Option<PathBuf> {
    const MARKER: &str = "Output is being written to: ";
    let rest = &text[text.find(MARKER)? + MARKER.len()..];
    let path = rest.lines().next()?;
    let path = match path.find(".output") {
        Some(end) => &path[..end + ".output".len()],
        None => path.split_whitespace().next()?.trim_end_matches('.'),
    };
    (!path.is_empty()).then(|| PathBuf::from(path))
}
