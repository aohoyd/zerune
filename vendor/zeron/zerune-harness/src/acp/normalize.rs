use serde_json::Value;
use zerune_proto::{AgentEvent, SlashCommand, TodoItem, TodoStatus, ToolCall, ToolDiff};

pub(crate) const OUTPUT_CAP: usize = 16 * 1024;

pub(crate) const DIFF_TEXT_CAP: usize = 64 * 1024;

fn str_field(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_owned()
}

pub(crate) fn cap_text(text: &str, cap: usize) -> String {
    if text.len() <= cap {
        return text.to_owned();
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = text[..end].to_owned();
    out.push_str("\n… [truncated]");
    out
}

fn content_block_text(block: &Value) -> Option<&str> {
    (block.get("type").and_then(Value::as_str) == Some("text"))
        .then(|| block.get("text").and_then(Value::as_str))
        .flatten()
}

pub(crate) fn chunk_text(update: &Value) -> Option<String> {
    let text = content_block_text(update.get("content")?)?;
    (!text.is_empty()).then(|| text.to_owned())
}

fn tool_output(update: &Value) -> Option<String> {
    let parts: Vec<&str> = update
        .get("content")?
        .as_array()?
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("content"))
        .filter_map(|c| content_block_text(c.get("content")?))
        .filter(|t| !t.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(cap_text(&parts.join("\n"), OUTPUT_CAP))
}

const DIFF_CONTEXT_LINES: usize = 3;

fn trim_unchanged_diff_edges<'a>(old: &'a str, new: &'a str) -> (&'a str, &'a str, Option<usize>) {
    if old.len() <= DIFF_TEXT_CAP && new.len() <= DIFF_TEXT_CAP {
        return (old, new, None);
    }
    let old_lines: Vec<&str> = old.split_inclusive('\n').collect();
    let new_lines: Vec<&str> = new.split_inclusive('\n').collect();
    if old_lines.len() <= 1 && new_lines.len() <= 1 {
        return (old, new, None);
    }
    let min_len = old_lines.len().min(new_lines.len());
    let mut prefix = 0;
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < min_len - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_changed_end = old_lines.len() - suffix;
    let new_changed_end = new_lines.len() - suffix;
    let old_changed_bytes: usize = old_lines[prefix..old_changed_end]
        .iter()
        .map(|l| l.len())
        .sum();
    let new_changed_bytes: usize = new_lines[prefix..new_changed_end]
        .iter()
        .map(|l| l.len())
        .sum();
    let mut remaining = DIFF_TEXT_CAP.saturating_sub(old_changed_bytes.max(new_changed_bytes));

    let mut start_line = prefix;
    let min_start = prefix.saturating_sub(DIFF_CONTEXT_LINES);
    while start_line > min_start {
        let candidate = start_line - 1;
        let line_bytes = old_lines[candidate].len();
        if line_bytes > remaining {
            break;
        }
        remaining -= line_bytes;
        start_line = candidate;
    }

    let mut trailing = 0;
    let max_trailing = DIFF_CONTEXT_LINES.min(suffix);
    while trailing < max_trailing {
        let line_bytes = old_lines[old_changed_end + trailing].len();
        if line_bytes > remaining {
            break;
        }
        remaining -= line_bytes;
        trailing += 1;
    }

    let old_end_line = old_changed_end + trailing;
    let new_end_line = new_changed_end + trailing;

    let slice_lines = |src: &'a str, lines: &[&str], start: usize, end: usize| -> &'a str {
        let start_byte: usize = lines[..start].iter().map(|l| l.len()).sum();
        let end_byte: usize = start_byte + lines[start..end].iter().map(|l| l.len()).sum::<usize>();
        &src[start_byte..end_byte]
    };

    (
        slice_lines(old, &old_lines, start_line, old_end_line),
        slice_lines(new, &new_lines, start_line, new_end_line),
        (start_line > 0).then_some(start_line + 1),
    )
}

fn slice_utf8_cap(text: &str, cap: usize) -> &str {
    if text.len() <= cap {
        return text;
    }
    let mut end = cap;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn slice_line_cap(text: &str, cap: usize) -> &str {
    let capped = slice_utf8_cap(text, cap);
    if capped.len() == text.len() {
        return capped;
    }
    match capped.rfind(['\n', '\r']) {
        Some(pos) if pos > 0 => &capped[..=pos],
        _ => capped,
    }
}

fn take_slices_within_budget(slices: &[&str], budget: usize) -> String {
    let mut out = String::new();
    for s in slices {
        if out.len() + s.len() > budget {
            break;
        }
        out.push_str(s);
    }
    if out.is_empty() && !slices.is_empty() && budget > 0 {
        out.push_str(slice_line_cap(slices[0], budget));
    }
    out
}

fn cap_diff_window(
    old_win: &str,
    new_win: &str,
) -> (String, String, bool, Option<u64>, Option<u64>) {
    if old_win.len() <= DIFF_TEXT_CAP && new_win.len() <= DIFF_TEXT_CAP {
        return (old_win.to_owned(), new_win.to_owned(), false, None, None);
    }
    let text_diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(100))
        .diff_lines(old_win, new_win);
    let mut total_additions = 0u64;
    let mut total_deletions = 0u64;
    for change in text_diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Insert => total_additions += 1,
            similar::ChangeTag::Delete => total_deletions += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    // Use similar's own line slices so op ranges stay 1-to-1 even on bare `\r` line endings.
    let old_slices = text_diff.old_slices();
    let new_slices = text_diff.new_slices();
    let mut fit_old_bytes = 0usize;
    let mut fit_new_bytes = 0usize;
    let mut kept_change = false;
    let mut oversized_op: Option<similar::DiffOp> = None;
    for op in text_diff.ops() {
        let old_range = op.old_range();
        let new_range = op.new_range();
        let op_old_bytes: usize = old_slices[old_range.clone()].iter().map(|l| l.len()).sum();
        let op_new_bytes: usize = new_slices[new_range.clone()].iter().map(|l| l.len()).sum();
        if fit_old_bytes + op_old_bytes <= DIFF_TEXT_CAP
            && fit_new_bytes + op_new_bytes <= DIFF_TEXT_CAP
        {
            fit_old_bytes += op_old_bytes;
            fit_new_bytes += op_new_bytes;
            if op.tag() != similar::DiffTag::Equal {
                kept_change = true;
            }
        } else {
            if kept_change && op.tag() == similar::DiffTag::Equal {
                for (ol, nl) in old_slices[old_range]
                    .iter()
                    .zip(new_slices[new_range].iter())
                    .take(DIFF_CONTEXT_LINES)
                {
                    if fit_old_bytes + ol.len() > DIFF_TEXT_CAP
                        || fit_new_bytes + nl.len() > DIFF_TEXT_CAP
                    {
                        break;
                    }
                    fit_old_bytes += ol.len();
                    fit_new_bytes += nl.len();
                }
            } else if !kept_change {
                oversized_op = Some(*op);
            }
            break;
        }
    }
    let (old_excerpt, new_excerpt) = if kept_change {
        (
            old_win[..fit_old_bytes].to_owned(),
            new_win[..fit_new_bytes].to_owned(),
        )
    } else if let Some(op) = oversized_op
        && op.tag() != similar::DiffTag::Equal
    {
        // Build the partial preview strictly from the aligned oversized op so we never
        // clip unrelated subsequent lines (e.g., showing unchanged lines as deleted).
        let rem_old = DIFF_TEXT_CAP.saturating_sub(fit_old_bytes);
        let rem_new = DIFF_TEXT_CAP.saturating_sub(fit_new_bytes);
        let mut old_out = old_win[..fit_old_bytes].to_owned();
        let mut new_out = new_win[..fit_new_bytes].to_owned();
        if !op.old_range().is_empty() {
            old_out.push_str(&take_slices_within_budget(
                &old_slices[op.old_range()],
                rem_old,
            ));
        }
        if !op.new_range().is_empty() {
            new_out.push_str(&take_slices_within_budget(
                &new_slices[op.new_range()],
                rem_new,
            ));
        }
        (old_out, new_out)
    } else {
        (String::new(), String::new())
    };
    (
        old_excerpt,
        new_excerpt,
        true,
        Some(total_additions),
        Some(total_deletions),
    )
}

fn tool_diff(update: &Value) -> Option<ToolDiff> {
    let diff = update
        .get("content")?
        .as_array()?
        .iter()
        .find(|c| c.get("type").and_then(Value::as_str) == Some("diff"))?;
    let path = str_field(diff, "path");
    if path.is_empty() {
        return None;
    }
    let raw_old = diff.get("oldText").and_then(Value::as_str);
    let raw_new = diff.get("newText").and_then(Value::as_str).unwrap_or("");
    Some(windowed_diff(path, raw_old, raw_new))
}

fn windowed_diff(path: String, raw_old: Option<&str>, raw_new: &str) -> ToolDiff {
    let (old_text, new_text, start_line, truncated, total_additions, total_deletions) =
        match raw_old {
            Some(old) => {
                let (old_win, new_win, start_line) = trim_unchanged_diff_edges(old, raw_new);
                let (old_out, new_out, truncated, total_additions, total_deletions) =
                    cap_diff_window(old_win, new_win);
                (
                    Some(old_out),
                    new_out,
                    start_line,
                    truncated,
                    total_additions,
                    total_deletions,
                )
            }
            None => {
                if raw_new.len() > DIFF_TEXT_CAP {
                    let total_additions = raw_new.lines().count() as u64;
                    let capped = slice_utf8_cap(raw_new, DIFF_TEXT_CAP);
                    let capped = match capped.rfind('\n') {
                        Some(pos) if pos > 0 => &capped[..=pos],
                        _ => capped,
                    };
                    (
                        None,
                        capped.to_owned(),
                        None,
                        true,
                        Some(total_additions),
                        Some(0),
                    )
                } else {
                    (None, raw_new.to_owned(), None, false, None, None)
                }
            }
        };
    ToolDiff {
        path,
        old_text,
        new_text,
        start_line,
        truncated,
        total_additions,
        total_deletions,
    }
}

pub(crate) fn file_diff(path: String, old_text: Option<&str>, new_text: &str) -> Option<ToolDiff> {
    if old_text.unwrap_or("") == new_text {
        return None;
    }
    Some(windowed_diff(path, old_text, new_text))
}

pub(crate) fn xai_tool_name(update: &Value) -> Option<&str> {
    update.get("_meta")?.get("x.ai/tool")?.get("name")?.as_str()
}

fn first_location(update: &Value) -> Option<String> {
    let path = update.get("locations")?.as_array()?.first()?.get("path")?;
    path.as_str().filter(|p| !p.is_empty()).map(str::to_owned)
}

fn is_placeholder_title(title: &str) -> bool {
    matches!(
        title.trim(),
        "grep"
            | "Find"
            | "Terminal"
            | "Read File"
            | "Edit File"
            | "Delete File"
            | "Web Search"
            | "Web Fetch"
            | "Codebase Search"
            | "Read TODOs"
            | "Update TODOs"
            | "Read Lints"
            | "Task: Subagent task"
            | "Subagent task"
            | "List MCP Resources"
            | "Fetch MCP Resource"
    )
}

fn unwrap_command_title(title: &str) -> Option<String> {
    let inner = title.trim().strip_prefix('`')?.strip_suffix('`')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'`') {
            chars.next();
            out.push('`');
        } else {
            out.push(c);
        }
    }
    let out = out.trim();
    if out.is_empty() || is_placeholder_title(out) {
        None
    } else {
        Some(out.to_owned())
    }
}

fn arg_from_title(title: &str) -> Option<String> {
    let t = title.trim();
    if t.is_empty() || is_placeholder_title(t) {
        None
    } else {
        Some(t.to_owned())
    }
}

pub(super) fn typed_call(update: &Value) -> ToolCall {
    typed_call_with_kind(update, None)
}

fn typed_call_with_kind(update: &Value, remembered_kind: Option<&str>) -> ToolCall {
    let kind = update
        .get("kind")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or(remembered_kind)
        .unwrap_or("other");
    let title = str_field(update, "title");
    let raw = update.get("rawInput").filter(|v| !v.is_null());
    let raw_str = |key: &str| -> Option<String> {
        raw.and_then(|r| r.get(key))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    match kind {
        "execute" => ToolCall::Exec {
            command: raw_str("command")
                .or_else(|| raw_str("CommandLine"))
                .or_else(|| unwrap_command_title(&title))
                .or_else(|| arg_from_title(&title))
                .unwrap_or_default(),
        },
        "read" => ToolCall::ReadFile {
            path: raw_str("path")
                .or_else(|| raw_str("file_path"))
                .or_else(|| raw_str("filePath"))
                .or_else(|| raw_str("AbsolutePath"))
                .or_else(|| first_location(update))
                .or_else(|| arg_from_title(&title))
                .unwrap_or_default(),
        },
        "edit" | "delete" | "move" => {
            if let Some(diff) = tool_diff(update) {
                if diff.old_text.is_none() {
                    ToolCall::WriteFile {
                        path: diff.path,
                        content: None,
                    }
                } else {
                    ToolCall::EditFile {
                        path: diff.path,
                        old_string: None,
                        new_string: None,
                    }
                }
            } else {
                match raw_str("path")
                    .or_else(|| raw_str("file_path"))
                    .or_else(|| raw_str("filePath"))
                    .or_else(|| raw_str("TargetFile"))
                    .or_else(|| raw_str("AbsolutePath"))
                    .or_else(|| first_location(update))
                {
                    Some(path) if kind == "edit" => ToolCall::EditFile {
                        path,
                        old_string: None,
                        new_string: None,
                    },
                    path => ToolCall::ApplyPatch { path },
                }
            }
        }
        "search" => {
            if let Some(query) = raw_str("searchTerm") {
                ToolCall::WebSearch { query }
            } else {
                ToolCall::Search {
                    pattern: raw_str("pattern")
                        .or_else(|| raw_str("Pattern"))
                        .or_else(|| raw_str("globPattern"))
                        .or_else(|| raw_str("query"))
                        .or_else(|| raw_str("Query"))
                        .or_else(|| arg_from_title(&title))
                        .unwrap_or_default(),
                    path: raw_str("path")
                        .or_else(|| raw_str("SearchPath"))
                        .or_else(|| raw_str("SearchDirectory")),
                }
            }
        }
        "fetch" => match raw_str("url").or_else(|| raw_str("Url")) {
            Some(url) => ToolCall::WebFetch { url, prompt: None },
            None => ToolCall::WebSearch {
                query: raw_str("searchTerm")
                    .or_else(|| raw_str("query"))
                    .or_else(|| raw_str("Query"))
                    .or_else(|| arg_from_title(&title))
                    .unwrap_or_default(),
            },
        },
        _ if tool_diff(update).is_some() => {
            let diff = tool_diff(update).expect("guarded");
            if diff.old_text.is_none() {
                ToolCall::WriteFile {
                    path: diff.path,
                    content: None,
                }
            } else {
                ToolCall::EditFile {
                    path: diff.path,
                    old_string: None,
                    new_string: None,
                }
            }
        }
        _ if xai_tool_name(update) == Some("spawn_subagent") => ToolCall::Unknown {
            name: raw_str("description")
                .map(|d| format!("Agent: {d}"))
                .unwrap_or_else(|| "Agent".into()),
            input: raw.cloned(),
        },
        _ if update
            .get("_meta")
            .and_then(|m| m.get("cognition.ai/inferenceToolName"))
            .and_then(Value::as_str)
            == Some("run_subagent") =>
        {
            ToolCall::Unknown {
                name: raw_str("title")
                    .map(|d| format!("Agent: {d}"))
                    .unwrap_or_else(|| "Agent".into()),
                input: raw.cloned(),
            }
        }
        _ if raw.is_some_and(|r| r.get("subagent_type").is_some() && r.get("prompt").is_some()) => {
            ToolCall::Unknown {
                name: raw_str("description")
                    .map(|d| format!("Agent: {d}"))
                    .unwrap_or_else(|| "Agent".into()),
                input: raw.cloned(),
            }
        }
        _ if update
            .get("rawOutput")
            .and_then(|r| r.get("metadata"))
            .is_some_and(|m| {
                m.get("sessionId").is_some() && m.get("parentSessionId").is_some()
            }) =>
        {
            ToolCall::Unknown {
                name: if title.is_empty() {
                    "Agent".into()
                } else {
                    format!("Agent: {title}")
                },
                input: raw.cloned(),
            }
        }
        _ if raw_str("_toolName").as_deref() == Some("task") => ToolCall::Unknown {
            name: raw_str("description")
                .filter(|d| d != "Subagent task")
                .map(|d| format!("Task: {d}"))
                .or_else(|| arg_from_title(&title))
                .unwrap_or_else(|| {
                    if title.is_empty() {
                        "Task".into()
                    } else {
                        title
                    }
                }),
            input: raw.cloned(),
        },
        _ => ToolCall::Unknown {
            name: if title.is_empty() { kind.into() } else { title },
            input: raw.cloned(),
        },
    }
}



pub(crate) type ToolKinds = std::collections::HashMap<String, Kind>;

pub(crate) enum Kind {
    Execute,
    Other(String),
}

impl Kind {
    // ACP also uses "execute" for shell commands. A code input identifies
    // the script. Later title-only deltas must not replace its original input.
    fn from_update(update: &Value, previous: Option<&Self>) -> Option<Self> {
        let raw = &update["rawInput"];
        let kind = update["kind"].as_str().filter(|s| !s.is_empty());
        let execution = match (kind, previous) {
            (None, Some(Self::Other(old))) => old == "execute",
            _ => kind == Some("execute"),
        };
        if raw["code"].is_string()
            && (raw["_toolName"] == "execute" || update["title"] == "execute"
                || (execution && raw["command"].is_null() && raw["CommandLine"].is_null()))
        {
            return Some(Self::Execute);
        }
        if matches!(previous, Some(Self::Execute)) {
            return None;
        }
        kind.map(|k| Self::Other(k.to_owned()))
    }
}

pub(crate) fn map_update_with_kinds(
    update: &Value,
    tool_kinds: &mut ToolKinds,
) -> Vec<AgentEvent> {
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    match kind {
        "agent_message_chunk" => chunk_text(update)
            .map(|text| vec![AgentEvent::TextDelta { text }])
            .unwrap_or_default(),
        "agent_thought_chunk" => chunk_text(update)
            .map(|text| vec![AgentEvent::ReasoningDelta { text }])
            .unwrap_or_default(),
        "user_message_chunk" => Vec::new(),
        "tool_call" | "tool_call_update" => {
            let id = str_field(update, "toolCallId");
            if kind == "tool_call" {
                tool_kinds.remove(&id);
            }
            if !id.is_empty()
                && let Some(next) = Kind::from_update(update, tool_kinds.get(&id))
            {
                tool_kinds.insert(id.clone(), next);
            }
            let mut events = Vec::new();
            let remembered = tool_kinds.get(&id);
            let execute = matches!(remembered, Some(Kind::Execute));
            let call = match remembered {
                Some(Kind::Execute) => update["rawInput"]["code"].is_string().then(|| ToolCall::Unknown {
                    name: "execute".into(),
                    input: Some(update["rawInput"].clone()),
                }),
                other if kind == "tool_call" || update.get("kind").is_some()
                    || update.get("title").is_some() || update.get("rawInput").is_some()
                    || tool_diff(update).is_some() => {
                    let prior = match other {
                        Some(Kind::Other(k)) => Some(k.as_str()),
                        _ => None,
                    };
                    Some(typed_call_with_kind(update, prior))
                }
                _ => None,
            };
            if let Some(call) = call {
                events.push(AgentEvent::ToolCall { id: id.clone(), call });
            }
            if let Some(resolved) = resolved_result(update, id.clone(), execute) {
                tool_kinds.remove(&id);
                events.push(resolved);
            }
            events
        }
        "plan" => {
            let items = update
                .get("entries")
                .and_then(Value::as_array)
                .map(|a| a.as_slice())
                .unwrap_or_default()
                .iter()
                .map(|e| {
                    TodoItem::new(
                        str_field(e, "content"),
                        TodoStatus::parse(e.get("status").and_then(Value::as_str).unwrap_or("")),
                    )
                })
                .collect();
            vec![
                AgentEvent::ToolCall {
                    id: zerune_proto::LIVE_PLAN_TOOL_ID.into(),
                    call: ToolCall::Todo { items },
                },
                AgentEvent::ToolResult {
                    id: zerune_proto::LIVE_PLAN_TOOL_ID.into(),
                    is_error: false,
                    output: None,
                    diff: None,
                    preview_paths: Vec::new(),
                    metadata: None,
                    image_payloads: Vec::new(),
                    exit_code: None,
                },
            ]
        }
        "available_commands_update" => {
            let commands = parse_commands(update.get("availableCommands"));
            vec![AgentEvent::AvailableCommands { commands }]
        }
        "usage_update" => {
            let tokens = update.get("used").and_then(Value::as_u64);
            let window = ["max", "limit", "size", "contextWindow", "context_window"]
                .iter()
                .find_map(|key| update.get(*key).and_then(Value::as_u64))
                .filter(|n| *n > 0);
            if tokens.is_some() || window.is_some() {
                vec![AgentEvent::ContextUsage { tokens, window }]
            } else {
                Vec::new()
            }
        }
        "current_mode_update" | "config_option_update" | "session_info_update" => Vec::new(),
        _ => Vec::new(),
    }
}

fn resolved_result(update: &Value, id: String, execute: bool) -> Option<AgentEvent> {
    let status = update.get("status").and_then(Value::as_str)?;
    let is_error = match status {
        "completed" => false,
        "failed"
        | "error"
        | "errored"
        | "cancelled"
        | "canceled"
        | "rejected"
        | "stopped"
        | "interrupted" => true,
        _ => return None,
    };
    Some(AgentEvent::ToolResult {
        id,
        is_error,
        output: tool_output(update),
        diff: tool_diff(update),
        preview_paths: Vec::new(),
        metadata: execute.then(|| zerune_proto::ExecuteMetadata::from_result(&update["rawOutput"])).flatten(),
        image_payloads: Vec::new(),
        exit_code: None,
    })
}

pub(crate) fn parse_commands(value: Option<&Value>) -> Vec<SlashCommand> {
    value
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let name = str_field(c, "name");
            (!name.is_empty()).then(|| SlashCommand {
                name,
                description: str_field(c, "description"),
                input_hint: c
                    .get("input")
                    .and_then(|i| i.get("hint"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        })
        .collect()
}

pub(crate) fn preferred_allow_option(options: &[Value]) -> Option<String> {
    let by_kind = |kind: &str| {
        options
            .iter()
            .find(|o| o.get("kind").and_then(Value::as_str) == Some(kind))
    };
    by_kind("allow_always")
        .or_else(|| by_kind("allow_once"))
        .or_else(|| options.first())
        .map(|o| str_field(o, "optionId"))
        .filter(|id| !id.is_empty())
}
