use serde_json::Value;
use zerune_proto::{
    AgentEvent, DoneStatus, TodoItem, TodoStatus, ToolCall, ToolDiff, ToolReview, ToolReviewStatus,
};

use crate::acp::normalize::file_diff;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Started,
    Completed,
}

fn field<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| v.get(*k))
}

fn str_field(v: &Value, keys: &[&str]) -> String {
    field(v, keys)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

pub(crate) fn delta_text(params: &Value) -> Option<String> {
    field(params, &["delta", "textDelta"])
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[derive(Default)]
pub(crate) struct ReasoningStream {
    last_part: Option<(String, bool, u64)>,
    announced_summary: Option<(String, u64)>,
    trailing_newlines: usize,
}

impl ReasoningStream {
    pub(crate) fn map(&mut self, method: &str, params: &Value) -> Vec<AgentEvent> {
        let id = item_id(params);
        let summary = method != "item/reasoning/textDelta";
        let index = field(
            params,
            if summary {
                &["summaryIndex", "summary_index"]
            } else {
                &["contentIndex", "content_index"]
            },
        )
        .and_then(Value::as_u64)
        .or_else(|| {
            self.announced_summary
                .as_ref()
                .filter(|(item, _)| summary && item == &id)
                .map(|(_, index)| *index)
        })
        .unwrap_or(0);
        if method == "item/reasoning/summaryPartAdded" {
            self.announced_summary = Some((id, index));
            return Vec::new();
        }
        let Some(text) = delta_text(params) else {
            return Vec::new();
        };
        let part = (id, summary, index);
        let mut events = Vec::new();
        if self.last_part.as_ref().is_some_and(|last| last != &part) {
            let leading_newlines = text.chars().take_while(|&c| c == '\n').count();
            let missing = 2usize.saturating_sub(self.trailing_newlines + leading_newlines);
            if missing > 0 {
                events.push(AgentEvent::ReasoningDelta {
                    text: "\n".repeat(missing),
                });
                self.trailing_newlines += missing;
            }
        }
        let trailing = text.chars().rev().take_while(|&c| c == '\n').count();
        self.trailing_newlines = if trailing == text.len() {
            self.trailing_newlines + trailing
        } else {
            trailing
        };
        self.last_part = Some(part);
        events.push(AgentEvent::ReasoningDelta { text });
        events
    }
}

pub(crate) fn auto_review_event(params: &Value) -> Option<AgentEvent> {
    let id = str_field(params, &["targetItemId", "target_item_id"]);
    if id.is_empty() {
        return None;
    }
    let review = params.get("review")?;
    let status = match str_field(review, &["status"]).as_str() {
        "inProgress" | "in_progress" => ToolReviewStatus::Reviewing,
        "approved" => ToolReviewStatus::Approved,
        "denied" => ToolReviewStatus::Denied,
        "timedOut" | "timed_out" => ToolReviewStatus::TimedOut,
        _ => return None,
    };
    let text = |keys: &[&str]| Some(str_field(review, keys)).filter(|s| !s.trim().is_empty());
    Some(AgentEvent::ToolReviewed {
        id,
        review: ToolReview {
            status,
            risk: text(&["riskLevel", "risk_level"]),
            reason: text(&["rationale"]),
        },
    })
}

pub(crate) fn item_id(params: &Value) -> String {
    str_field(params, &["itemId", "item_id"])
}

pub(crate) fn turn_id(params: &Value) -> String {
    params
        .get("turn")
        .map(|t| str_field(t, &["id"]))
        .unwrap_or_default()
}

pub(crate) fn turn_error_message(params: &Value, limits: Option<&Value>) -> Option<String> {
    params
        .get("turn")
        .and_then(|t| t.get("error"))
        .filter(|e| !e.is_null())
        .map(|e| codex_error_text(e, limits))
}

pub(crate) const SIGNED_OUT_MESSAGE: &str = "Codex's credentials were rejected. Run codex login \
     (or check the API key for your model provider), then send again.";

pub(crate) fn codex_error_text(error: &Value, limits: Option<&Value>) -> String {
    let message = str_field(error, &["message"]);
    let details = error
        .get("additionalDetails")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|d| !d.is_empty());
    let info = error.get("codexErrorInfo").unwrap_or(&Value::Null);
    let code = match info {
        Value::String(code) => Some(code.as_str()),
        Value::Object(variant) => variant.keys().next().map(String::as_str),
        _ => None,
    };
    let http_status = info
        .as_object()
        .and_then(|variant| variant.values().next())
        .and_then(|detail| detail.get("httpStatusCode"))
        .and_then(Value::as_u64);
    let limit = match (code, http_status) {
        (Some("unauthorized"), _) | (_, Some(401)) => return SIGNED_OUT_MESSAGE.to_owned(),
        (Some("usageLimitExceeded"), _) => Some("Codex usage limit reached"),
        (Some("rateLimitExceeded"), _) | (_, Some(429)) => Some("Codex rate limit reached"),
        _ => None,
    };
    let text = details.map(str::to_owned).unwrap_or_else(|| {
        if message.is_empty() {
            error.to_string()
        } else {
            message
        }
    });
    let Some(limit) = limit else {
        return text;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    match limits.and_then(|limits| limit_reset_in(limits, now)) {
        Some(wait) => format!("{limit} — it resets in {}.", describe_wait(wait)),
        None if text.is_empty() => format!("{limit}."),
        None => format!("{limit}. {text}"),
    }
}

fn limit_reset_in(limits: &Value, now: i64) -> Option<i64> {
    ["primary", "secondary"]
        .iter()
        .filter_map(|key| limits.get(*key))
        .filter(|window| {
            window
                .get("usedPercent")
                .and_then(Value::as_f64)
                .is_some_and(|used| used >= 100.0)
        })
        .filter_map(|window| window.get("resetsAt").and_then(Value::as_i64))
        .max()
        .map(|at| (at - now).max(0))
}

fn describe_wait(secs: i64) -> String {
    let minutes = (secs + 59) / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => "under a minute".into(),
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, 0, _) => format!("{d}d"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

pub(crate) fn merge_rate_limits(held: &mut Option<Value>, params: &Value) {
    let Some(update) = params.get("rateLimits").and_then(Value::as_object) else {
        return;
    };
    let held = held.get_or_insert_with(|| Value::Object(Default::default()));
    if let Some(held) = held.as_object_mut() {
        for (key, value) in update {
            if !value.is_null() {
                held.insert(key.clone(), value.clone());
            }
        }
    }
}

pub(crate) struct ErrorNotice {
    pub(crate) message: String,
    pub(crate) will_retry: bool,
}

pub(crate) fn error_notice(params: &Value, limits: Option<&Value>) -> ErrorNotice {
    let message = match params.get("error").filter(|e| e.is_object()) {
        Some(error) => codex_error_text(error, limits),
        None => str_field(params, &["message"]),
    };
    ErrorNotice {
        message: if message.is_empty() {
            "Codex error".into()
        } else {
            message
        },
        will_retry: params
            .get("willRetry")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

pub(crate) fn settle_turn_error(
    params: &Value,
    held: Option<String>,
    limits: Option<&Value>,
) -> (Option<String>, Option<String>) {
    let failed = params.pointer("/turn/status").and_then(Value::as_str) == Some("failed");
    match turn_error_message(params, limits) {
        Some(error) => (Some(error), None),
        None if failed => (
            Some(held.unwrap_or_else(|| "Codex turn failed".to_owned())),
            None,
        ),
        None => (None, held),
    }
}

pub(crate) fn usage_event(params: &Value) -> Option<AgentEvent> {
    let last = field(params, &["tokenUsage", "token_usage"])?.get("last")?;
    let count = |keys: &[&str]| {
        field(last, keys)
            .and_then(Value::as_u64)
            .unwrap_or_default()
    };
    Some(AgentEvent::Usage {
        input_tokens: count(&["inputTokens", "input_tokens"]),
        output_tokens: count(&["outputTokens", "output_tokens"]),
    })
}

pub(crate) fn context_usage_event(params: &Value) -> Option<AgentEvent> {
    let usage = field(params, &["tokenUsage", "token_usage"])?;
    let last = usage.get("last");
    let tokens = last
        .and_then(|last| field(last, &["totalTokens", "total_tokens"]).and_then(Value::as_u64))
        .or_else(|| {
            let last = last?;
            let input = field(last, &["inputTokens", "input_tokens"])?.as_u64()?;
            Some(
                input.saturating_add(
                    field(last, &["outputTokens", "output_tokens"])
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                ),
            )
        });
    let window = field(usage, &["modelContextWindow", "model_context_window"])
        .and_then(Value::as_u64)
        .filter(|n| *n > 0);
    (tokens.is_some() || window.is_some()).then_some(AgentEvent::ContextUsage { tokens, window })
}

fn tool_lifecycle(phase: Phase, id: String, call: ToolCall, is_error: bool) -> Vec<AgentEvent> {
    match phase {
        Phase::Started => vec![AgentEvent::ToolCall { id, call }],
        Phase::Completed => vec![
            AgentEvent::ToolCall {
                id: id.clone(),
                call,
            },
            AgentEvent::ToolResult {
                id,
                is_error,
                output: None,
                diff: None,
                preview_paths: Vec::new(),
                metadata: None,
                image_payloads: Vec::new(),
                exit_code: None,
            },
        ],
    }
}

fn file_change_call(changes: &[(String, String)]) -> ToolCall {
    match changes {
        [(path, kind)] if kind == "add" => ToolCall::WriteFile {
            path: path.clone(),
            content: None,
        },
        [(path, kind)] if kind == "update" => ToolCall::EditFile {
            path: path.clone(),
            old_string: None,
            new_string: None,
        },
        [(path, _)] => ToolCall::ApplyPatch {
            path: Some(path.clone()),
        },
        _ => ToolCall::ApplyPatch { path: None },
    }
}

fn change_kind(change: &Value) -> &str {
    change
        .get("kind")
        .and_then(|k| k.as_str().or_else(|| k.get("type")?.as_str()))
        .filter(|k| matches!(*k, "add" | "delete" | "update"))
        .unwrap_or("update")
}

fn file_change_diff(item: &Value) -> Option<ToolDiff> {
    let [change] = item.get("changes")?.as_array()?.as_slice() else {
        return None;
    };
    let path = str_field(change, &["path"]);
    let text = change.get("diff")?.as_str()?;
    if path.is_empty() {
        return None;
    }
    match change_kind(change) {
        "add" => file_diff(path, None, text),
        "delete" => file_diff(path, Some(text), ""),
        _ => {
            let mut lines = text.lines().skip_while(|l| !l.starts_with("@@"));
            lines.next()?;
            let (mut old, mut new) = (String::new(), String::new());
            for line in lines {
                let (sides, text): (&mut [&mut String], &str) = match line.split_at_checked(1) {
                    Some(("@", _)) => return None,
                    Some((" ", text)) => (&mut [&mut old, &mut new], text),
                    Some(("-", text)) => (&mut [&mut old], text),
                    Some(("+", text)) => (&mut [&mut new], text),
                    _ => continue,
                };
                for side in sides {
                    side.push_str(text);
                    side.push('\n');
                }
            }
            file_diff(path, Some(&old), &new)
        }
    }
}

pub(crate) fn plan_update_events(params: &Value) -> Vec<AgentEvent> {
    let Some(plan) = params.get("plan").and_then(Value::as_array) else {
        return Vec::new();
    };
    let items = plan
        .iter()
        .map(|step| {
            TodoItem::new(
                str_field(step, &["step"]),
                TodoStatus::parse(&str_field(step, &["status"])),
            )
        })
        .collect();
    tool_lifecycle(
        Phase::Completed,
        zerune_proto::LIVE_PLAN_TOOL_ID.into(),
        ToolCall::Todo { items },
        false,
    )
}

pub(crate) fn item_type(item: &Value) -> &str {
    item.get("type").and_then(Value::as_str).unwrap_or("")
}

pub(super) fn is_collab_spawn(item: &Value) -> bool {
    matches!(
        item_type(item),
        "collabAgentToolCall" | "collab_agent_tool_call"
    ) && matches!(
        item.get("tool").and_then(Value::as_str),
        Some("spawnAgent" | "spawn_agent")
    )
}

pub(super) fn collab_spawn_child(item: &Value) -> Option<&str> {
    if !is_collab_spawn(item)
        || matches!(
            item.get("status").and_then(Value::as_str),
            Some("failed" | "errored")
        )
    {
        return None;
    }
    let receivers = field(item, &["receiverThreadIds", "receiver_thread_ids"])?.as_array()?;
    match receivers.as_slice() {
        [child] => child.as_str().filter(|id| !id.is_empty()),
        _ => None,
    }
}

pub(crate) fn map_item(phase: Phase, item: &Value) -> Vec<AgentEvent> {
    let id = str_field(item, &["id"]);
    let status = str_field(item, &["status"]);
    match item_type(item) {
        "imageGeneration" | "image_generation" => {
            let call = ToolCall::Unknown {
                name: "Generate image".into(),
                input: None,
            };
            if phase == Phase::Started {
                return vec![AgentEvent::ToolCall { id, call }];
            }
            let path = str_field(item, &["savedPath", "saved_path"]);
            let failure = item.get("failure").filter(|v| !v.is_null());
            let error = if let Some(failure) = failure {
                Some(
                    if matches!(
                        failure.get("type").and_then(Value::as_str),
                        Some("usageLimitExceeded" | "usage_limit_exceeded")
                    ) {
                        "Image generation usage limit exceeded"
                    } else {
                        "Image generation failed"
                    },
                )
            } else if matches!(status.as_str(), "failed" | "cancelled" | "canceled") {
                Some("Image generation failed")
            } else if path.trim().is_empty() {
                Some("Image generation completed without a saved file")
            } else {
                None
            };
            let mut events = vec![
                AgentEvent::ToolCall {
                    id: id.clone(),
                    call,
                },
                AgentEvent::ToolResult {
                    id: id.clone(),
                    is_error: error.is_some(),
                    output: None,
                    diff: None,
                    preview_paths: Vec::new(),
                    metadata: None,
                    image_payloads: Vec::new(),
                    exit_code: None,
                },
            ];
            if let Some(message) = error {
                events.push(AgentEvent::Error {
                    message: message.into(),
                });
            } else {
                let name = std::path::Path::new(&path)
                    .file_name()
                    .and_then(|v| v.to_str())
                    .unwrap_or("generated.png")
                    .to_owned();
                events.push(AgentEvent::GeneratedImage {
                    id: format!("{id}:image"),
                    path,
                    name,
                    mime_type: String::new(),
                });
            }
            events
        }
        "commandExecution" | "command_execution" => match phase {
            Phase::Started => vec![AgentEvent::ToolCall {
                id,
                call: ToolCall::Exec {
                    command: str_field(item, &["command"]),
                },
            }],
            Phase::Completed => {
                let exit_code = field(item, &["exitCode", "exit_code"])
                    .and_then(Value::as_i64)
                    .and_then(|code| i32::try_from(code).ok());
                let output = field(item, &["aggregatedOutput", "aggregated_output"])
                    .and_then(Value::as_str)
                    .and_then(zerune_proto::command_output_cap);
                vec![AgentEvent::ToolResult {
                    id,
                    is_error: status == "failed" || exit_code.is_some_and(|code| code != 0),
                    output,
                    diff: None,
                    preview_paths: Vec::new(),
                    metadata: None,
                    image_payloads: Vec::new(),
                    exit_code,
                }]
            }
        },
        "fileChange" | "file_change" => {
            let changes: Vec<(String, String)> = item
                .get("changes")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|c| (str_field(c, &["path"]), change_kind(c).to_owned()))
                .collect();
            let mut events = tool_lifecycle(
                phase,
                id,
                file_change_call(&changes),
                status == "failed" || status == "declined",
            );
            if let Some(AgentEvent::ToolResult {
                is_error: false,
                diff,
                ..
            }) = events.last_mut()
            {
                *diff = file_change_diff(item);
            }
            events
        }
        "imageView" | "image_view" => tool_lifecycle(
            phase,
            id,
            ToolCall::ReadFile {
                path: str_field(item, &["path"]),
            },
            false,
        ),
        "mcpToolCall" | "mcp_tool_call" => match phase {
            Phase::Started => {
                let input = item.get("arguments").filter(|v| !v.is_null()).cloned();
                vec![AgentEvent::ToolCall {
                    id,
                    call: ToolCall::Mcp {
                        server: str_field(item, &["server"]),
                        tool: str_field(item, &["tool"]),
                        input,
                    },
                }]
            }
            Phase::Completed => {
                let result = &item["result"];
                let metadata = (item["tool"] == "execute")
                    .then(|| zerune_proto::ExecuteMetadata::from_result(result))
                    .flatten();
                let output = metadata.as_ref().and_then(|_| {
                    result["structuredContent"]["output"].as_str()
                        .or_else(|| result["content"].as_array()?.iter().find_map(|part| part["text"].as_str()))
                        .or_else(|| item["error"]["message"].as_str())
                        .and_then(zerune_proto::command_output_cap)
                });
                vec![AgentEvent::ToolResult {
                    id,
                    is_error: status == "failed",
                    output,
                    diff: None,
                    preview_paths: Vec::new(),
                    metadata,
                    image_payloads: Vec::new(),
                    exit_code: None,
                }]
            }
        },
        "webSearch" | "web_search" => tool_lifecycle(
            phase,
            id,
            ToolCall::WebSearch {
                query: str_field(item, &["query"]),
            },
            false,
        ),
        "todoList" | "todo_list" => {
            let items = item
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|t| {
                    let done =
                        field(t, &["completed", "done"]).and_then(Value::as_bool) == Some(true);
                    TodoItem::new(
                        str_field(t, &["text"]),
                        if done {
                            TodoStatus::Completed
                        } else {
                            TodoStatus::Pending
                        },
                    )
                })
                .collect();
            tool_lifecycle(phase, id, ToolCall::Todo { items }, false)
        }
        "error" => vec![AgentEvent::Error {
            message: str_field(item, &["message"]),
        }],
        "collabAgentToolCall" | "collab_agent_tool_call" => {
            let tool = str_field(item, &["tool"]);
            let name = if is_collab_spawn(item) {
                "Agent".to_owned()
            } else {
                match tool.as_str() {
                    "sendInput" | "send_input" => "Send agent message".to_owned(),
                    "wait" => "Wait for agents".to_owned(),
                    "closeAgent" | "close_agent" => "Close agent".to_owned(),
                    "resumeAgent" | "resume_agent" => "Resume agent".to_owned(),
                    _ => format!("Agent control: {tool}"),
                }
            };
            tool_lifecycle(
                phase,
                id,
                ToolCall::Unknown {
                    name,
                    input: Some(item.clone()),
                },
                matches!(status.as_str(), "failed" | "errored"),
            )
        }
        "subAgentActivity" | "sub_agent_activity" => {
            if !matches!(
                item.get("kind").and_then(Value::as_str),
                Some("started" | "spawned")
            ) {
                return Vec::new();
            }
            let name = str_field(item, &["agentPath"])
                .rsplit('/')
                .find(|s| !s.is_empty())
                .map(|leaf| format!("Agent: {leaf}"))
                .unwrap_or_else(|| "Agent".to_owned());
            tool_lifecycle(
                phase,
                id,
                ToolCall::Unknown {
                    name,
                    input: Some(item.clone()),
                },
                matches!(str_field(item, &["kind"]).as_str(), "failed" | "errored"),
            )
        }
        _ => Vec::new(),
    }
}

pub(crate) fn user_message_text(item: &Value) -> Option<String> {
    let text = str_field(item, &["text"]);
    if !text.trim().is_empty() {
        return Some(text);
    }
    let joined: String = item
        .get("content")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n\n");
    (!joined.trim().is_empty()).then_some(joined)
}

#[derive(Default)]
pub(super) struct ChildStream {
    reasoning: ReasoningStream,
    streamed_text: std::collections::HashSet<String>,
    completed_items: std::collections::VecDeque<String>,
    completed_turns: std::collections::VecDeque<String>,
    settled: bool,
    held_error: Option<String>,
}

fn remember(ids: &mut std::collections::VecDeque<String>, id: String) -> bool {
    if id.is_empty() {
        return true;
    }
    if ids.contains(&id) {
        return false;
    }
    if ids.len() == 256 {
        ids.pop_front();
    }
    ids.push_back(id);
    true
}

impl ChildStream {
    pub(super) fn map(&mut self, child: &str, method: &str, params: &Value) -> Vec<AgentEvent> {
        if method == "turn/started" {
            let id = turn_id(params);
            if !id.is_empty() && self.completed_turns.contains(&id) {
                return Vec::new();
            }
            if self.settled {
                self.settled = false;
                return vec![AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: None,
                }];
            }
            return Vec::new();
        }
        if matches!(method, "item/started" | "item/completed") {
            let item = params.get("item").unwrap_or(&Value::Null);
            let phase = if method == "item/started" {
                Phase::Started
            } else {
                Phase::Completed
            };
            if phase == Phase::Completed
                && !remember(&mut self.completed_items, str_field(item, &["id"]))
            {
                return Vec::new();
            }
            if matches!(item_type(item), "userMessage" | "user_message") {
                return if phase == Phase::Completed {
                    user_message_text(item)
                        .map(|text| {
                            self.settled = false;
                            AgentEvent::UserMessage { text }
                        })
                        .into_iter()
                        .collect()
                } else {
                    Vec::new()
                };
            }
            if self.settled {
                return Vec::new();
            }
            if matches!(item_type(item), "agentMessage" | "agent_message") {
                if phase == Phase::Started {
                    return Vec::new();
                }
                let mut events = Vec::new();
                if !self.streamed_text.remove(&str_field(item, &["id"])) {
                    let text = str_field(item, &["text"]);
                    if !text.is_empty() {
                        events.push(AgentEvent::TextDelta { text });
                    }
                }
                events.push(AgentEvent::TextDelta {
                    text: "\n\n".into(),
                });
                return events;
            }
            return map_item(phase, item);
        }
        if self.settled {
            return Vec::new();
        }
        match method {
            "item/agentMessage/delta" => {
                let id = item_id(params);
                if !id.is_empty() && self.completed_items.contains(&id) {
                    return Vec::new();
                }
                self.streamed_text.insert(id);
                delta_text(params)
                    .map(|text| AgentEvent::TextDelta { text })
                    .into_iter()
                    .collect()
            }
            "item/reasoning/textDelta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/summaryPartAdded" => self.reasoning.map(method, params),
            "turn/completed" | "turn/failed" | "turn/aborted" | "thread/closed" => {
                if method != "thread/closed"
                    && !remember(&mut self.completed_turns, turn_id(params))
                {
                    return Vec::new();
                }
                self.settled = true;
                self.streamed_text.clear();
                let (error, notice) = match settle_turn_error(params, self.held_error.take(), None)
                {
                    (None, held) if method == "turn/failed" => (held, None),
                    settled => settled,
                };
                let status = if method == "turn/failed"
                    || error.is_some()
                    || params.pointer("/turn/status").and_then(Value::as_str) == Some("failed")
                {
                    DoneStatus::Errored
                } else if method == "turn/aborted"
                    || params.pointer("/turn/status").and_then(Value::as_str) == Some("interrupted")
                {
                    DoneStatus::Interrupted
                } else {
                    DoneStatus::Completed
                };
                notice
                    .map(|message| AgentEvent::Error { message })
                    .into_iter()
                    .chain([AgentEvent::Done {
                        status,
                        result: None,
                        error,
                        session_id: Some(child.to_owned()),
                    }])
                    .collect()
            }
            "error" => {
                let notice = error_notice(params, None);
                if notice.will_retry {
                    tracing::debug!(
                        target: "zerune_harness::codex",
                        child, "subagent retrying: {}", notice.message
                    );
                } else {
                    self.held_error = Some(notice.message);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }
}

pub(crate) fn notification_thread_id(method: &str, params: &Value) -> Option<String> {
    if method == "thread/started" {
        return params
            .get("thread")
            .and_then(|t| t.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    field(params, &["threadId", "thread_id"])
        .and_then(Value::as_str)
        .map(str::to_owned)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChildRoute {
    Subagent,
    Consumed,
    Parent,
}

pub(crate) fn route_child_notification(method: &str) -> ChildRoute {
    match method {
        "item/started"
        | "item/completed"
        | "item/agentMessage/delta"
        | "item/reasoning/textDelta"
        | "item/reasoning/summaryTextDelta"
        | "item/reasoning/summaryPartAdded"
        | "turn/started"
        | "turn/completed"
        | "turn/failed"
        | "turn/aborted"
        | "error"
        | "thread/closed" => ChildRoute::Subagent,
        "thread/status/changed"
        | "thread/tokenUsage/updated"
        | "item/commandExecution/outputDelta"
        | "item/fileChange/outputDelta"
        | "item/fileChange/patchUpdated"
        | "item/plan/delta"
        | "turn/plan/updated"
        | "turn/diff/updated"
        | "thread/name/updated"
        | "thread/settings/updated"
        | "rawResponseItem/completed"
        | "thread/archived"
        | "thread/unarchived"
        | "thread/compacted"
        | "thread/started" => ChildRoute::Consumed,
        _ => ChildRoute::Parent,
    }
}
