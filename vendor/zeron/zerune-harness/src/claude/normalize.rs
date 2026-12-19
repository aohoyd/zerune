use serde_json::Value;
use zerune_proto::{AgentEvent, DoneStatus, HarnessId, TodoItem, TodoStatus, ToolCall, ToolDiff};

use super::wire::{ContentBlock, Frame, MessageFrame, ResultFrame};
use crate::acp::normalize::file_diff;

fn assistant_error_text(code: &str) -> String {
    match code {
        "authentication_failed" => "Authentication failed — sign in to Claude again.".into(),
        "oauth_org_not_allowed" => "This organization isn't allowed to use Claude here.".into(),
        "billing_error" => "Billing error — check your Claude plan or payment method.".into(),
        "rate_limit" => "Claude usage limit reached — try again after the limit resets.".into(),
        "overloaded" => "Claude is overloaded right now — try again shortly.".into(),
        "invalid_request" => "The request was rejected as invalid.".into(),
        "model_not_found" => "The selected model isn't available.".into(),
        "server_error" => "Claude had a server error — try again.".into(),
        "max_output_tokens" => "The reply hit the maximum output length.".into(),
        "unknown" => "Claude returned an unspecified error.".into(),
        other => format!("Claude error: {other}"),
    }
}

fn rate_window_label(kind: &str) -> &'static str {
    match kind {
        "five_hour" => "5-hour",
        "seven_day" | "seven_day_overage_included" => "weekly",
        "seven_day_opus" => "weekly (Opus)",
        "seven_day_sonnet" => "weekly (Sonnet)",
        "overage" => "overage",
        _ => "usage",
    }
}

fn result_error_text(subtype: &str) -> &'static str {
    match subtype {
        "error_max_turns" => "The run hit the maximum number of turns.",
        "error_max_budget_usd" => "The run hit its cost budget.",
        "error_max_structured_output_retries" => "The run exhausted its structured-output retries.",
        _ => "The run ended with an error.",
    }
}

fn is_internal_diagnostic(message: &str) -> bool {
    message.contains("[ede_diagnostic]")
}

const CONTEXT_FULL: &str =
    "The conversation no longer fits the model's context window. Run /compact or start a new chat.";

fn terminal_reason_text(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "api_error" => "Claude gave up after repeated API errors.",
        "prompt_too_long" => CONTEXT_FULL,
        "blocking_limit" => CONTEXT_FULL,
        "malformed_tool_use_exhausted" => "Claude gave up after repeated malformed tool calls.",
        "budget_exhausted" => "Claude stopped: the turn's token budget ran out.",
        "structured_output_retry_exhausted" => {
            "Claude could not produce the requested structured output."
        }
        "tool_deferred_unavailable" => {
            "Claude could not resume a deferred tool call: the tool is no longer available."
        }
        "turn_setup_failed" => "Claude could not start the turn.",
        "rapid_refill_breaker" => {
            "Claude stopped: the context refilled too quickly after compaction."
        }
        "image_error" => "Claude stopped: an image in the conversation could not be processed.",
        "model_error" => "Claude stopped: the model returned an error.",
        _ => return None,
    })
}

fn aborted(f: &ResultFrame) -> bool {
    matches!(
        f.terminal_reason.as_deref(),
        Some("aborted_streaming" | "aborted_tools")
    )
}

fn api_failure(f: &ResultFrame) -> Option<String> {
    let reason = f.terminal_reason.as_deref().unwrap_or("");
    let status = f.api_error_status;
    if !f.is_error && !matches!(status, Some(429 | 529)) && terminal_reason_text(reason).is_none() {
        return None;
    }
    let detail = f
        .result
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(|r| {
            let mut r = r.to_owned();
            if r.len() > 500 {
                let mut end = 500;
                while !r.is_char_boundary(end) {
                    end -= 1;
                }
                r.truncate(end);
                r.push('…');
            }
            r
        });
    let too_long = detail
        .as_deref()
        .is_some_and(|d| d.to_ascii_lowercase().contains("prompt is too long"));
    let headline = match status {
        Some(429) => Some("Claude rate limit reached — try again after it resets."),
        Some(529) => Some("Claude is overloaded right now — try again shortly."),
        _ if too_long => Some(CONTEXT_FULL),
        _ => terminal_reason_text(reason).filter(|_| reason != "api_error" || detail.is_none()),
    };
    Some(match (headline, detail) {
        (Some(headline), Some(detail)) if headline != CONTEXT_FULL => {
            format!("{headline} {detail}")
        }
        (Some(headline), _) => headline.to_owned(),
        (None, Some(detail)) => detail,
        (None, None) => "Claude's API request failed.".to_owned(),
    })
}

fn str_field(input: &Value, key: &str) -> String {
    input.get(key).and_then(Value::as_str).unwrap_or("").into()
}

fn opt_str_field(input: &Value, key: &str) -> Option<String> {
    input.get(key).and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn decode_tool_use(name: &str, input: &Value) -> ToolCall {
    match name {
        "Bash" => ToolCall::Exec {
            command: str_field(input, "command"),
        },
        "Read" => ToolCall::ReadFile {
            path: str_field(input, "file_path"),
        },
        "Write" => ToolCall::WriteFile {
            path: str_field(input, "file_path"),
            content: opt_str_field(input, "content"),
        },
        "Edit" => ToolCall::EditFile {
            path: str_field(input, "file_path"),
            old_string: opt_str_field(input, "old_string"),
            new_string: opt_str_field(input, "new_string"),
        },
        "Grep" => ToolCall::Search {
            pattern: str_field(input, "pattern"),
            path: opt_str_field(input, "path"),
        },
        "Glob" => ToolCall::Glob {
            pattern: str_field(input, "pattern"),
        },
        "WebFetch" => ToolCall::WebFetch {
            url: str_field(input, "url"),
            prompt: opt_str_field(input, "prompt"),
        },
        "WebSearch" => ToolCall::WebSearch {
            query: str_field(input, "query"),
        },
        "TodoWrite" => ToolCall::Todo {
            items: input
                .get("todos")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|t| {
                    TodoItem::new(
                        str_field(t, "content"),
                        TodoStatus::parse(t.get("status").and_then(Value::as_str).unwrap_or("")),
                    )
                })
                .collect(),
        },
        "Agent" | "Task" => {
            let description = str_field(input, "description");
            ToolCall::Unknown {
                name: if description.is_empty() {
                    "Agent".into()
                } else {
                    format!("Agent: {description}")
                },
                input: (!input.is_null()).then(|| input.clone()),
            }
        }
        _ => match name.strip_prefix("mcp__").and_then(|r| r.split_once("__")) {
            Some((server, tool)) => ToolCall::Mcp {
                server: server.into(),
                tool: tool.into(),
                input: (!input.is_null()).then(|| input.clone()),
            },
            None => ToolCall::Unknown {
                name: name.into(),
                input: (!input.is_null()).then(|| input.clone()),
            },
        },
    }
}

fn forked_skill_call(input: Value) -> ToolCall {
    let name = match input
        .get("skill")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        Some(skill) => format!("Agent: /{skill}"),
        None => "Agent".into(),
    };
    ToolCall::Unknown {
        name,
        input: (!input.is_null()).then_some(input),
    }
}

fn new_message_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn tag(parent: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: parent.to_owned(),
        event: Box::new(event),
    }
}

fn subagent_message(
    paths: &mut std::collections::HashMap<String, String>,
    parent: &str,
    f: &MessageFrame,
) -> Vec<AgentEvent> {
    let mut out: Vec<AgentEvent> = f
        .message
        .blocks()
        .filter_map(|b: ContentBlock| match b.kind.as_str() {
            "text" if !b.text.is_empty() => Some(tag(
                parent,
                AgentEvent::TextDelta {
                    text: format!("{}\n\n", b.text.trim_end()),
                },
            )),
            "thinking" if !b.thinking.trim().is_empty() => Some(tag(
                parent,
                AgentEvent::ReasoningDelta {
                    text: format!("{}\n\n", b.thinking.trim_end()),
                },
            )),
            "tool_use" => {
                let call = decode_tool_use(&b.name, &b.input);
                remember_tool_file(paths, &b.id, &call);
                Some(tag(
                    parent,
                    AgentEvent::ToolCall {
                        id: b.id.clone(),
                        call,
                    },
                ))
            }
            _ => None,
        })
        .collect();
    if let Some(code) = &f.error {
        out.push(tag(
            parent,
            AgentEvent::Error {
                message: assistant_error_text(code),
            },
        ));
    }
    out
}

fn remember_tool_file(
    paths: &mut std::collections::HashMap<String, String>,
    id: &str,
    call: &ToolCall,
) {
    if id.is_empty() {
        return;
    }
    let path = match call {
        ToolCall::ReadFile { path }
        | ToolCall::WriteFile { path, .. }
        | ToolCall::EditFile { path, .. } => path.as_str(),
        _ => return,
    };
    let name = file_basename(path);
    if name.is_empty() {
        return;
    }
    paths.insert(id.to_owned(), name.to_owned());
}

fn empty_tool_result(id: impl Into<String>, is_error: bool) -> AgentEvent {
    AgentEvent::ToolResult {
        id: id.into(),
        is_error,
        output: None,
        diff: None,
        preview_paths: Vec::new(),
        metadata: None,
        image_payloads: Vec::new(),
        exit_code: None,
    }
}

enum CommandKind {
    Shell { background: bool },
    Execute,
}

type Commands = std::collections::HashMap<String, CommandKind>;

fn note_commands(f: &MessageFrame, commands: &mut Commands) {
    for b in f.message.blocks().filter(|b| b.kind == "tool_use") {
        let kind = match b.name.as_str() {
            "Bash" => CommandKind::Shell { background: b.input["run_in_background"] == true },
            "execute" => CommandKind::Execute,
            name if name.starts_with("mcp__") && name.ends_with("__execute") => CommandKind::Execute,
            _ => continue,
        };
        commands.insert(b.id, kind);
    }
}

fn tool_result(b: &ContentBlock, command: Option<CommandKind>) -> AgentEvent {
    let is_error = b.is_error.unwrap_or(false);
    let (output, exit_code) = match command {
        Some(CommandKind::Execute) => (zerune_proto::command_output_cap(&result_text(&b.content)), None),
        Some(CommandKind::Shell { background }) => {
            let text = result_text(&b.content);
            let (code, rest) = match text
                .strip_prefix("Exit code ")
                .map(|r| r.split_once('\n').unwrap_or((r, "")))
                .and_then(|(n, rest)| {
                    Some((n.split_whitespace().next()?.parse::<i32>().ok()?, rest))
                }) {
                Some((code, rest)) => (Some(code), rest),
                None => (None, text.as_str()),
            };
            let exit = code.or((!is_error && !background).then_some(0));
            (zerune_proto::command_output_cap(rest), exit)
        }
        None => (None, None),
    };
    AgentEvent::ToolResult {
        id: b.tool_use_id.clone(),
        is_error,
        output,
        diff: None,
        preview_paths: Vec::new(),
        metadata: None,
        image_payloads: Vec::new(),
        exit_code,
    }
}

fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn path_safe(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn is_synthetic_user_text(text: &str) -> bool {
    let text = text.trim();
    if text.starts_with("<system-reminder>") || text.starts_with("[Request interrupted") {
        return true;
    }
    is_image_note(text)
}

fn is_image_note(text: &str) -> bool {
    if text.contains('\n') {
        return false;
    }
    let Some(rest) = text
        .strip_prefix("[Image: ")
        .and_then(|rest| rest.strip_suffix(']'))
    else {
        return false;
    };
    if let Some(path) = rest.strip_prefix("source: ") {
        return !path.trim().is_empty() && !path.contains(['[', ']']);
    }
    rest.strip_prefix("original ").is_some_and(sizes_note)
}

fn sizes_note(text: &str) -> bool {
    fn dimensions(text: &str) -> Option<&str> {
        let (width, rest) = text.split_once('x')?;
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        (!width.is_empty() && width.bytes().all(|b| b.is_ascii_digit()) && digits > 0)
            .then(|| &rest[digits..])
    }
    dimensions(text)
        .and_then(|rest| rest.strip_prefix(", displayed at "))
        .and_then(dimensions)
        .is_some_and(|rest| !rest.contains(['[', ']']))
}

const MAX_TOOL_RESULT_IMAGES: usize = 4;

fn is_base64_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')
}

fn compact_base64(data: &str) -> Option<String> {
    let limit = zerune_proto::IMAGE_MAX_BYTES.div_ceil(3) * 4;
    let mut count = 0usize;
    for byte in data.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if !is_base64_byte(byte) {
            return None;
        }
        count += 1;
        if count > limit {
            return None;
        }
    }
    if count == 0 {
        return None;
    }
    if count == data.len() {
        return Some(data.to_owned());
    }
    Some(
        data.bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .map(char::from)
            .collect(),
    )
}

fn push_tool_image(out: &mut Vec<zerune_proto::ToolResultImage>, name: &str, data: &str) {
    if out.len() >= MAX_TOOL_RESULT_IMAGES {
        return;
    }
    let Some(data_base64) = compact_base64(data) else {
        return;
    };
    out.push(zerune_proto::ToolResultImage {
        name: name.to_owned(),
        data_base64,
    });
}

fn images_in_content(content: Option<&Value>, name: &str) -> Vec<zerune_proto::ToolResultImage> {
    let mut out = Vec::new();
    let Some(blocks) = content.and_then(Value::as_array) else {
        return out;
    };
    for block in blocks {
        if out.len() >= MAX_TOOL_RESULT_IMAGES {
            break;
        }
        if block.get("type").and_then(Value::as_str) != Some("image") {
            continue;
        }
        if let Some(kind) = block.pointer("/source/type").and_then(Value::as_str)
            && kind != "base64"
        {
            continue;
        }
        let Some(data) = block
            .pointer("/source/data")
            .and_then(Value::as_str)
            .or_else(|| block.get("data").and_then(Value::as_str))
        else {
            continue;
        };
        push_tool_image(&mut out, name, data);
    }
    out
}

fn image_from_tool_use_result(
    value: Option<&Value>,
    name: &str,
) -> Option<zerune_proto::ToolResultImage> {
    let value = value?;
    if value.get("type").and_then(Value::as_str) != Some("image") {
        return None;
    }
    let data = value.pointer("/file/base64").and_then(Value::as_str)?;
    let data_base64 = compact_base64(data)?;
    Some(zerune_proto::ToolResultImage {
        name: name.to_owned(),
        data_base64,
    })
}

fn edit_diff(result: &Value) -> Option<ToolDiff> {
    let path = result
        .get("filePath")?
        .as_str()
        .filter(|p| !p.is_empty())?
        .to_owned();
    let content = result.get("content").and_then(Value::as_str);
    let original = result.get("originalFile").and_then(Value::as_str);
    match result.get("type").and_then(Value::as_str) {
        Some("create") => file_diff(path, None, content?),
        Some("update") => file_diff(path, Some(original?), content?),
        _ => {
            let original = original?;
            let patched = apply_patch(original, result.get("structuredPatch")?.as_array()?)?;
            file_diff(path, Some(original), &patched)
        }
    }
}

fn apply_patch(original: &str, hunks: &[Value]) -> Option<String> {
    let src: Vec<&str> = original.split_inclusive('\n').collect();
    let mut out = String::with_capacity(original.len());
    let mut at = 0;
    for hunk in hunks {
        let old_start = usize::try_from(hunk.get("oldStart")?.as_u64()?).ok()?;
        let old_lines = usize::try_from(hunk.get("oldLines")?.as_u64()?).ok()?;
        let start = if old_lines == 0 {
            old_start.min(src.len())
        } else {
            old_start.checked_sub(1)?
        };
        if start < at || start > src.len() {
            return None;
        }
        out.extend(src[at..start].iter().copied());
        at = start;
        let mut last_added = false;
        for line in hunk.get("lines")?.as_array()? {
            let line = line.as_str()?;
            last_added = match line.split_at_checked(1)? {
                ("+", text) => {
                    out.push_str(text);
                    out.push('\n');
                    true
                }
                ("\\", _) => {
                    if last_added {
                        out.pop();
                    }
                    false
                }
                (side @ (" " | "-"), text) => {
                    let have = *src.get(at)?;
                    let bare = have.strip_suffix('\n').unwrap_or(have);
                    if bare != text && bare.strip_suffix('\r') != Some(text) {
                        return None;
                    }
                    if side == " " {
                        out.push_str(have);
                    }
                    at += 1;
                    false
                }
                _ => return None,
            };
        }
        if at - start != old_lines {
            return None;
        }
    }
    out.extend(src[at..].iter().copied());
    Some(out)
}

fn file_basename(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or("image.png")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transcript {
    Conversation,
    Empty,
    Unknown,
}

struct TypedFork {
    chip: String,
    task: String,
    echo: Option<String>,
    status: Option<DoneStatus>,
    session: String,
    seen: std::collections::HashSet<String>,
    replayed: Option<bool>,
}

pub(crate) struct Normalizer {
    saw_init: bool,
    last_model: Option<String>,
    agent_tasks: std::collections::HashMap<String, String>,
    agent_tool_spawns: std::collections::HashMap<String, String>,
    skill_calls: std::collections::HashMap<String, Value>,
    agent_spawn_tools: std::collections::HashSet<String>,
    tool_paths: std::collections::HashMap<String, String>,
    command_calls: Commands,
    typed_fork: Option<TypedFork>,
    fork_transcripts: bool,
    assistant_message_id: String,
    pub session_id: Option<String>,
    turn_error_shown: bool,
    pending_limit: Option<String>,
    limit_shown: bool,
    retry_noticed: bool,
}

impl Normalizer {
    pub fn new() -> Self {
        Self {
            saw_init: false,
            last_model: None,
            agent_tasks: std::collections::HashMap::new(),
            agent_tool_spawns: std::collections::HashMap::new(),
            skill_calls: std::collections::HashMap::new(),
            agent_spawn_tools: std::collections::HashSet::new(),
            tool_paths: std::collections::HashMap::new(),
            command_calls: std::collections::HashMap::new(),
            typed_fork: None,
            fork_transcripts: true,
            assistant_message_id: new_message_id(),
            session_id: None,
            turn_error_shown: false,
            pending_limit: None,
            limit_shown: false,
            retry_noticed: false,
        }
    }

    fn tool_result_events(
        &mut self,
        frame: &MessageFrame,
        clear_inline_skills: bool,
    ) -> Vec<AgentEvent> {
        let mut pending = Vec::new();
        for block in frame.message.blocks() {
            if block.kind != "tool_result" {
                continue;
            }
            if clear_inline_skills {
                self.skill_calls.remove(&block.tool_use_id);
            }
            let name = self
                .tool_paths
                .remove(&block.tool_use_id)
                .unwrap_or_else(|| "image.png".into());
            let images = images_in_content(Some(&block.content), &name);
            let command = self.command_calls.remove(&block.tool_use_id);
            let execute = matches!(command, Some(CommandKind::Execute));
            let event = tool_result(&block, command);
            pending.push((event, name, images, execute));
        }
        if pending.len() == 1 && pending[0].2.is_empty() {
            let name = pending[0].1.clone();
            if let Some(image) = image_from_tool_use_result(frame.tool_use_result.as_ref(), &name) {
                pending[0].2.push(image);
            }
        }
        // tool_use_result belongs to the whole frame. Never assign one
        // execution's nested calls to a sibling in a batched response.
        if let [(AgentEvent::ToolResult { is_error, diff, metadata, .. }, _, _, execute)] = pending.as_mut_slice()
            && let Some(result) = frame.tool_use_result.as_ref()
        {
            if !*is_error {
                *diff = edit_diff(result);
            }
            if *execute {
                *metadata = zerune_proto::ExecuteMetadata::from_result(result);
            }
        }
        pending
            .into_iter()
            .map(|(mut event, _name, images, _)| {
                if let AgentEvent::ToolResult { image_payloads, .. } = &mut event {
                    *image_payloads = images;
                }
                event
            })
            .collect()
    }

    pub fn started(&self) -> bool {
        self.saw_init
    }

    pub async fn for_resume(config_root: &std::path::Path, session_id: &str) -> (Self, Transcript) {
        let config_root = config_root.to_owned();
        let session_id = session_id.to_owned();
        tokio::task::spawn_blocking(move || Self::restore_spawns(&config_root, &session_id))
            .await
            .unwrap_or_else(|_| (Self::new(), Transcript::Unknown))
    }

    fn restore_spawns(config_root: &std::path::Path, session_id: &str) -> (Self, Transcript) {
        use std::io::BufRead as _;
        let mut norm = Self::new();
        if session_id.is_empty()
            || !session_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return (norm, Transcript::Unknown);
        }
        let Ok(projects) = std::fs::read_dir(config_root.join("projects")) else {
            return (norm, Transcript::Unknown);
        };
        let Some(file) = projects.flatten().find_map(|project| {
            std::fs::File::open(project.path().join(format!("{session_id}.jsonl"))).ok()
        }) else {
            return (norm, Transcript::Unknown);
        };
        let mut transcript = Transcript::Empty;
        let mut doubtful = false;
        let mut reader = std::io::BufReader::with_capacity(1 << 16, file);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) => break,
                Err(_) => {
                    doubtful = true;
                    break;
                }
                Ok(_) => {}
            }
            let Ok(text) = std::str::from_utf8(&line) else {
                doubtful = true;
                continue;
            };
            if transcript == Transcript::Empty
                && (text.contains("\"type\":\"user\"") || text.contains("\"type\":\"assistant\""))
            {
                match serde_json::from_str::<Value>(text) {
                    Ok(record) => {
                        if matches!(
                            record.get("type").and_then(Value::as_str),
                            Some("user" | "assistant")
                        ) {
                            transcript = Transcript::Conversation;
                        }
                    }
                    Err(_) => doubtful = true,
                }
            }
            if !(text.contains("\"Agent\"")
                || text.contains("\"Task\"")
                || text.contains("agentId"))
            {
                continue;
            }
            let Ok(record) = serde_json::from_str::<Value>(text) else {
                continue;
            };
            if record.get("isSidechain").and_then(Value::as_bool) == Some(true)
                || !record.get("parent_tool_use_id").is_none_or(Value::is_null)
            {
                continue;
            }
            let Some(blocks) = record.pointer("/message/content").and_then(Value::as_array) else {
                continue;
            };
            match record.get("type").and_then(Value::as_str) {
                Some("assistant") => {
                    for block in blocks {
                        if block.get("type").and_then(Value::as_str) == Some("tool_use")
                            && matches!(
                                block.get("name").and_then(Value::as_str),
                                Some("Agent" | "Task")
                            )
                            && let Some(id) = block
                                .get("id")
                                .and_then(Value::as_str)
                                .filter(|id| !id.is_empty())
                        {
                            norm.agent_spawn_tools.insert(id.to_owned());
                        }
                    }
                }
                Some("user") => {
                    if let Some(agent) = record
                        .pointer("/toolUseResult/agentId")
                        .and_then(Value::as_str)
                        .filter(|id| !id.is_empty())
                        && let Some(spawn) = blocks
                            .iter()
                            .filter(|b| {
                                b.get("type").and_then(Value::as_str) == Some("tool_result")
                            })
                            .filter_map(|b| b.get("tool_use_id").and_then(Value::as_str))
                            .find(|id| norm.agent_spawn_tools.contains(*id))
                    {
                        norm.agent_tasks
                            .entry(agent.to_owned())
                            .or_insert_with(|| spawn.to_owned());
                    }
                }
                _ => {}
            }
        }
        if doubtful && transcript == Transcript::Empty {
            transcript = Transcript::Unknown;
        }
        (norm, transcript)
    }

    pub fn rotate_for_steer(&mut self) -> (String, String) {
        let prev = std::mem::replace(&mut self.assistant_message_id, new_message_id());
        (prev, self.assistant_message_id.clone())
    }

    fn route<'a>(&'a self, parent: &'a str) -> &'a str {
        match &self.typed_fork {
            Some(fork) if parent.starts_with("forked-command-") => &fork.chip,
            _ => self
                .agent_tool_spawns
                .get(parent)
                .map_or(parent, String::as_str),
        }
    }

    pub(crate) fn settle_typed_fork(&mut self, turn: DoneStatus) -> Vec<AgentEvent> {
        let Some(fork) = self.typed_fork.take() else {
            return Vec::new();
        };
        self.agent_tasks.remove(&fork.task);
        self.agent_spawn_tools.remove(&fork.chip);
        if !fork.seen.is_empty() && fork.replayed == Some(false) {
            tracing::warn!(
                target: "zerune_harness::claude",
                chip = %fork.chip,
                "the typed fork's replay repeated no record read off disk; no longer reading forks' transcripts"
            );
            self.fork_transcripts = false;
        }
        let status = fork.status.unwrap_or(turn);
        vec![
            tag(
                &fork.chip,
                AgentEvent::Done {
                    status,
                    result: None,
                    error: None,
                    session_id: None,
                },
            ),
            empty_tool_result(&fork.chip, status == DoneStatus::Errored),
        ]
    }

    pub(crate) fn fork_to_follow(&self) -> Option<(&str, &str, &str)> {
        self.typed_fork
            .as_ref()
            .filter(|fork| {
                self.fork_transcripts
                    && fork.replayed.is_none()
                    && path_safe(&fork.session)
                    && path_safe(&fork.task)
            })
            .map(|fork| {
                (
                    fork.chip.as_str(),
                    fork.session.as_str(),
                    fork.task.as_str(),
                )
            })
    }

    pub(crate) fn fork_record(&mut self, record: Value) -> Vec<AgentEvent> {
        let Some(chip) = self
            .typed_fork
            .as_ref()
            .filter(|fork| fork.replayed.is_none())
            .map(|fork| fork.chip.clone())
        else {
            return Vec::new();
        };
        let assistant = match record.get("type").and_then(Value::as_str) {
            Some("assistant") => true,
            Some("user") => false,
            _ => return Vec::new(),
        };
        let Ok(f) = serde_json::from_value::<MessageFrame>(record) else {
            return Vec::new();
        };
        let events = if assistant {
            note_commands(&f, &mut self.command_calls);
            subagent_message(&mut self.tool_paths, &chip, &f)
        } else {
            self.tool_result_events(&f, false)
                .into_iter()
                .map(|event| tag(&chip, event))
                .collect()
        };
        if !events.is_empty()
            && let Some(uuid) = f.uuid
            && let Some(fork) = self.typed_fork.as_mut()
        {
            fork.seen.insert(uuid);
        }
        events
    }

    fn fork_repeat(&mut self, parent: &str, uuid: Option<&str>) -> bool {
        let Some(fork) = self.typed_fork.as_mut().filter(|fork| fork.chip == parent) else {
            return false;
        };
        let repeat = uuid.is_some_and(|uuid| fork.seen.contains(uuid));
        fork.replayed = Some(fork.replayed == Some(true) || repeat);
        repeat
    }

    pub fn normalize(&mut self, frame: Frame, interrupted: bool) -> Vec<AgentEvent> {
        match frame {
            Frame::System(f) => {
                if f.subtype == "task_notification" {
                    let parent = f
                        .task_id
                        .as_deref()
                        .and_then(|task| self.agent_tasks.get(task).map(String::as_str))
                        .or_else(|| f.tool_use_id.as_deref().filter(|t| !t.is_empty()));
                    let Some(parent) = parent else {
                        return Vec::new();
                    };
                    if !self.agent_spawn_tools.contains(parent) {
                        return Vec::new();
                    }
                    let status = match f.status.as_deref().unwrap_or("") {
                        "completed" | "complete" | "succeeded" | "success" => DoneStatus::Completed,
                        "failed" | "errored" | "error" => DoneStatus::Errored,
                        "killed" | "cancelled" | "canceled" | "stopped" | "interrupted" => {
                            DoneStatus::Interrupted
                        }
                        _ => return Vec::new(),
                    };
                    if let Some(fork) = self.typed_fork.as_mut().filter(|fork| fork.chip == parent)
                    {
                        fork.status = Some(status);
                        return Vec::new();
                    }
                    return vec![tag(
                        parent,
                        AgentEvent::Done {
                            status,
                            result: None,
                            error: None,
                            session_id: None,
                        },
                    )];
                }
                if f.subtype == "task_started"
                    && f.subagent_type.is_some()
                    && let (Some(task), Some(tool)) = (
                        f.task_id.as_deref().filter(|t| !t.is_empty()),
                        f.tool_use_id.as_deref().filter(|t| !t.is_empty()),
                    )
                {
                    let spawn = self
                        .agent_tasks
                        .entry(task.to_owned())
                        .or_insert_with(|| tool.to_owned());
                    self.agent_spawn_tools.insert(spawn.clone());
                    self.agent_tool_spawns
                        .insert(tool.to_owned(), spawn.clone());
                    return self
                        .skill_calls
                        .remove(tool)
                        .map(|input| AgentEvent::ToolCall {
                            id: tool.to_owned(),
                            call: forked_skill_call(input),
                        })
                        .into_iter()
                        .collect();
                }
                if f.subtype == "task_started"
                    && f.subagent_type.is_some()
                    && f.tool_use_id.as_deref().is_none_or(str::is_empty)
                    && let Some(task) = f.task_id.as_deref().filter(|t| !t.is_empty())
                    && let Some(name) = f
                        .description
                        .as_deref()
                        .and_then(|d| d.split_whitespace().next())
                        .and_then(|command| command.strip_prefix('/'))
                        .filter(|name| !name.is_empty())
                {
                    let mut out = self.settle_typed_fork(DoneStatus::Interrupted);
                    let chip = format!("forked-command-{name}-{task}");
                    self.agent_tasks.insert(task.to_owned(), chip.clone());
                    self.agent_spawn_tools.insert(chip.clone());
                    let prompt = f
                        .prompt
                        .as_ref()
                        .and_then(Value::as_str)
                        .filter(|p| !p.trim().is_empty());
                    out.push(AgentEvent::ToolCall {
                        id: chip.clone(),
                        call: forked_skill_call(serde_json::json!({ "skill": name })),
                    });
                    out.extend(prompt.map(|text| {
                        tag(
                            &chip,
                            AgentEvent::UserMessage {
                                text: text.to_owned(),
                            },
                        )
                    }));
                    self.typed_fork = Some(TypedFork {
                        chip,
                        task: task.to_owned(),
                        echo: prompt.map(str::to_owned),
                        status: None,
                        session: f.session_id.clone(),
                        seen: std::collections::HashSet::new(),
                        replayed: None,
                    });
                    return out;
                }
                if f.subtype == "api_retry" {
                    let attempt = f.attempt.unwrap_or(1);
                    tracing::info!(
                        target: "zerune_harness::claude",
                        attempt,
                        max = ?f.max_retries,
                        status = ?f.error_status,
                        delay_ms = ?f.retry_delay_ms,
                        "Claude API retry"
                    );
                    let mut out = vec![AgentEvent::ReasoningDelta {
                        text: String::new(),
                    }];
                    if attempt >= 3 && !self.retry_noticed {
                        self.retry_noticed = true;
                        let why = match (f.error_status, f.error.as_ref().and_then(Value::as_str)) {
                            (Some(429), _) | (_, Some("rate_limit")) => {
                                "is rate limited".to_owned()
                            }
                            (Some(529), _) | (_, Some("overloaded")) => "is overloaded".to_owned(),
                            (Some(status), _) => format!("returned an error ({status})"),
                            (None, _) => "could not be reached".to_owned(),
                        };
                        let of = f
                            .max_retries
                            .map(|m| format!(" of {m}"))
                            .unwrap_or_default();
                        out.push(AgentEvent::Error {
                            message: format!(
                                "The Claude API {why} — still retrying (attempt {attempt}{of})."
                            ),
                        });
                    }
                    return out;
                }
                if f.subtype == "status" && f.status.as_deref() == Some("compacting") {
                    return vec![AgentEvent::ReasoningDelta {
                        text: String::new(),
                    }];
                }
                if f.subtype == "compact_boundary" {
                    return f
                        .compact_metadata
                        .as_ref()
                        .and_then(|m| m.get("post_tokens"))
                        .and_then(Value::as_u64)
                        .map(|tokens| AgentEvent::ContextUsage {
                            tokens: Some(tokens),
                            window: None,
                        })
                        .into_iter()
                        .collect();
                }
                if f.subtype != "init" || self.saw_init {
                    return Vec::new();
                }
                self.saw_init = true;
                self.session_id = Some(f.session_id.clone());
                vec![AgentEvent::SessionStarted {
                    harness: HarnessId::ClaudeCode,
                    model: f.model,
                    tools: f.tools,
                    cwd: f.cwd,
                    session_id: f.session_id,
                    assistant_message_id: self.assistant_message_id.clone(),
                }]
            }

            Frame::StreamEvent(f) => {
                if f.event.kind != "content_block_delta" {
                    return Vec::new();
                }
                if let Some(parent) = &f.parent_tool_use_id {
                    let parent = self.route(parent);
                    return match f.event.delta.kind.as_str() {
                        "text_delta" => vec![tag(
                            parent,
                            AgentEvent::TextDelta {
                                text: f.event.delta.text,
                            },
                        )],
                        "thinking_delta" if !f.event.delta.thinking.is_empty() => vec![tag(
                            parent,
                            AgentEvent::ReasoningDelta {
                                text: f.event.delta.thinking,
                            },
                        )],
                        _ => Vec::new(),
                    };
                }
                match f.event.delta.kind.as_str() {
                    "text_delta" => vec![AgentEvent::TextDelta {
                        text: f.event.delta.text,
                    }],
                    "thinking_delta" => vec![AgentEvent::ReasoningDelta {
                        text: f.event.delta.thinking,
                    }],
                    "input_json_delta" => vec![AgentEvent::ReasoningDelta {
                        text: String::new(),
                    }],
                    _ => Vec::new(),
                }
            }

            Frame::Assistant(f) => {
                note_commands(&f, &mut self.command_calls);
                if let Some(parent) = &f.parent_tool_use_id {
                    let parent = &self.route(parent).to_owned();
                    if self.fork_repeat(parent, f.uuid.as_deref()) {
                        return Vec::new();
                    }
                    return subagent_message(&mut self.tool_paths, parent, &f);
                }
                for b in f.message.blocks() {
                    if b.kind != "tool_use" {
                        continue;
                    }
                    match b.name.as_str() {
                        "Agent" | "Task" => {
                            self.agent_spawn_tools.insert(b.id.clone());
                        }
                        "Skill" => {
                            self.skill_calls.insert(b.id.clone(), b.input.clone());
                        }
                        _ => {}
                    }
                }
                let mut out: Vec<AgentEvent> = f
                    .message
                    .blocks()
                    .filter(|b: &ContentBlock| b.kind == "tool_use")
                    .flat_map(|b| {
                        let decoded = decode_tool_use(&b.name, &b.input);
                        remember_tool_file(&mut self.tool_paths, &b.id, &decoded);
                        let call = AgentEvent::ToolCall {
                            id: b.id.clone(),
                            call: decoded,
                        };
                        let opening = matches!(b.name.as_str(), "Agent" | "Task")
                            .then(|| b.input.get("prompt"))
                            .flatten()
                            .and_then(Value::as_str)
                            .filter(|p| !p.trim().is_empty())
                            .map(|prompt| {
                                tag(
                                    &b.id,
                                    AgentEvent::UserMessage {
                                        text: prompt.to_owned(),
                                    },
                                )
                            });
                        let steer = (b.name == "SendMessage")
                            .then(|| {
                                let to = ["to", "recipient"]
                                    .iter()
                                    .find_map(|k| b.input.get(*k))
                                    .and_then(Value::as_str)?;
                                let spawn = self.agent_tasks.get(to)?;
                                let text = ["message", "content"]
                                    .iter()
                                    .find_map(|k| b.input.get(*k))
                                    .and_then(Value::as_str)
                                    .filter(|m| !m.trim().is_empty())?;
                                Some(tag(
                                    spawn,
                                    AgentEvent::UserMessage {
                                        text: text.to_owned(),
                                    },
                                ))
                            })
                            .flatten();
                        std::iter::once(call).chain(opening).chain(steer)
                    })
                    .collect();
                self.last_model = f.message.model.clone().or(self.last_model.take());
                if let Some(usage) = &f.message.usage {
                    let fields = [
                        "input_tokens",
                        "cache_read_input_tokens",
                        "cache_creation_input_tokens",
                    ];
                    if fields
                        .iter()
                        .any(|key| usage.get(*key).and_then(Value::as_u64).is_some())
                    {
                        let tokens = fields
                            .iter()
                            .filter_map(|key| usage.get(*key).and_then(Value::as_u64))
                            .fold(0u64, u64::saturating_add);
                        out.push(AgentEvent::ContextUsage {
                            tokens: Some(tokens),
                            window: None,
                        });
                    }
                }
                if let Some(code) = &f.error {
                    self.turn_error_shown = true;
                    let message = if code == "rate_limit" {
                        let pending = self.pending_limit.take();
                        self.limit_shown = true;
                        let text = f
                            .message
                            .blocks()
                            .filter(|b| b.kind == "text")
                            .map(|b| b.text.trim().to_owned())
                            .filter(|t| !t.is_empty())
                            .collect::<Vec<_>>()
                            .join("\n");
                        if !text.is_empty() {
                            text
                        } else {
                            pending.unwrap_or_else(|| assistant_error_text(code))
                        }
                    } else {
                        assistant_error_text(code)
                    };
                    out.push(AgentEvent::Error { message });
                }
                let (prev, _next) = self.rotate_for_steer();
                out.push(AgentEvent::AssistantMessageCompleted {
                    assistant_message_id: prev,
                });
                out
            }

            Frame::User(f) => {
                if let Some(parent) = &f.parent_tool_use_id {
                    let parent = &self.route(parent).to_owned();
                    if self.fork_repeat(parent, f.uuid.as_deref()) {
                        return Vec::new();
                    }
                    let mut out = self
                        .tool_result_events(&f, false)
                        .into_iter()
                        .map(|event| tag(parent, event))
                        .collect::<Vec<_>>();
                    if f.is_meta {
                        return out;
                    }
                    let mut echo = self
                        .typed_fork
                        .as_mut()
                        .filter(|fork| fork.chip == *parent)
                        .map(|fork| &mut fork.echo);
                    out.extend(
                        f.message
                            .blocks()
                            .filter(|b: &ContentBlock| {
                                b.kind == "text"
                                    && !b.text.trim().is_empty()
                                    && !is_synthetic_user_text(&b.text)
                                    && echo
                                        .as_mut()
                                        .and_then(|echo| {
                                            echo.take_if(|p| p.trim() == b.text.trim())
                                        })
                                        .is_none()
                            })
                            .map(|b| tag(parent, AgentEvent::UserMessage { text: b.text })),
                    );
                    return out;
                }
                self.tool_result_events(&f, true)
            }

            Frame::RateLimit(f) => {
                if !f.rate_limit_info.blocks() || self.limit_shown {
                    return Vec::new();
                }
                let window =
                    rate_window_label(f.rate_limit_info.rate_limit_type.as_deref().unwrap_or(""));
                self.pending_limit = Some(format!(
                    "Claude {window} limit reached — the turn was blocked. Try again after it resets."
                ));
                Vec::new()
            }

            Frame::Result(f) => {
                self.limit_shown = false;
                let limit = self.pending_limit.take();
                let error_shown = std::mem::take(&mut self.turn_error_shown) || limit.is_some();
                let limit = limit.map(|message| AgentEvent::Error { message });
                self.retry_noticed = false;
                if f.unreadable {
                    tracing::warn!(target: "zerune_harness::claude", "unreadable result frame");
                    let failed = f.is_error && !interrupted;
                    let status = if interrupted {
                        DoneStatus::Interrupted
                    } else if failed {
                        DoneStatus::Errored
                    } else {
                        DoneStatus::Completed
                    };
                    let mut out: Vec<AgentEvent> = limit.into_iter().collect();
                    out.extend(self.settle_typed_fork(status));
                    out.push(AgentEvent::Done {
                        status,
                        result: None,
                        error: (failed && !error_shown)
                            .then(|| "Claude's result for this turn could not be read.".to_owned()),
                        session_id: self.session_id.clone(),
                    });
                    return out;
                }
                let model_usage = self
                    .last_model
                    .as_ref()
                    .and_then(|model| {
                        f.model_usage.get(model).or_else(|| {
                            f.model_usage.values().find(|entry| {
                                entry.get("canonicalModel").and_then(Value::as_str)
                                    == Some(model.as_str())
                            })
                        })
                    })
                    .or_else(|| {
                        (f.model_usage.len() == 1)
                            .then(|| f.model_usage.values().next())
                            .flatten()
                    });
                let window = model_usage
                    .and_then(|entry| entry.get("contextWindow"))
                    .and_then(Value::as_u64)
                    .filter(|n| *n > 0);
                if let Some(id) = &f.session_id {
                    self.session_id = Some(id.clone());
                }
                let usage = AgentEvent::Usage {
                    input_tokens: f.usage.input_tokens,
                    output_tokens: f.usage.output_tokens,
                };
                let failure = (f.subtype == "success" && !interrupted && !aborted(&f))
                    .then(|| api_failure(&f))
                    .flatten();
                let done = if let Some(error) = failure {
                    AgentEvent::Done {
                        status: DoneStatus::Errored,
                        result: None,
                        error: (!error_shown).then_some(error),
                        session_id: f.session_id,
                    }
                } else if f.subtype == "success" {
                    AgentEvent::Done {
                        status: if interrupted || aborted(&f) {
                            DoneStatus::Interrupted
                        } else {
                            DoneStatus::Completed
                        },
                        result: f.result,
                        error: None,
                        session_id: f.session_id,
                    }
                } else {
                    let (diagnostics, errors): (Vec<String>, Vec<String>) = f
                        .errors
                        .iter()
                        .map(|e| match e {
                            Value::String(s) => s.clone(),
                            other => other.to_string(),
                        })
                        .partition(|m| is_internal_diagnostic(m));
                    for diagnostic in &diagnostics {
                        tracing::debug!(
                            target: "zerune_harness::claude",
                            "internal CLI diagnostic (not surfaced): {diagnostic}"
                        );
                    }
                    let error = if !errors.is_empty() {
                        Some(errors.join("; "))
                    } else {
                        match f.subtype.as_str() {
                            "error_max_turns"
                            | "error_max_budget_usd"
                            | "error_max_structured_output_retries" => {
                                Some(result_error_text(&f.subtype).to_owned())
                            }
                            _ if !diagnostics.is_empty() => None,
                            _ if error_shown => None,
                            _ => Some(result_error_text(&f.subtype).to_owned()),
                        }
                    };
                    let interrupted = interrupted || aborted(&f);
                    AgentEvent::Done {
                        status: if interrupted {
                            DoneStatus::Interrupted
                        } else {
                            DoneStatus::Errored
                        },
                        result: None,
                        error,
                        session_id: f.session_id,
                    }
                };
                let mut out: Vec<AgentEvent> = limit.into_iter().collect();
                if let Some(window) = window {
                    out.push(AgentEvent::ContextUsage {
                        tokens: None,
                        window: Some(window),
                    });
                }
                out.push(usage);
                if let AgentEvent::Done { status, .. } = &done {
                    out.extend(self.settle_typed_fork(*status));
                }
                out.push(done);
                out
            }

            Frame::ControlRequest(_)
            | Frame::ControlResponse(_)
            | Frame::CommandLifecycle(_)
            | Frame::Other => Vec::new(),
        }
    }
}
