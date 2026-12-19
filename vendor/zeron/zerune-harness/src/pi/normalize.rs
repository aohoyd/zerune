use serde_json::Value;
use std::collections::HashMap;
use zerune_proto::{AgentEvent, DoneStatus, ToolCall, ToolDiff};

pub(crate) struct Normalizer {
    label: &'static str,
    omp: bool,
    text: HashMap<usize, String>,
    thinking: HashMap<usize, String>,
    tools: HashMap<String, (String, Value)>,
    pub error: Option<String>,
    pub aborted: bool,
    pub window: Option<u64>,
}
impl Default for Normalizer {
    fn default() -> Self {
        Self::new("Pi")
    }
}
impl Normalizer {
    pub fn new(label: &'static str) -> Self {
        Self {
            label,
            omp: false,
            text: HashMap::new(),
            thinking: HashMap::new(),
            tools: HashMap::new(),
            error: None,
            aborted: false,
            window: None,
        }
    }
    pub fn for_omp(label: &'static str) -> Self {
        Self {
            omp: true,
            ..Self::new(label)
        }
    }
    pub fn reset(&mut self) {
        self.error = None;
        self.aborted = false;
        self.text.clear();
        self.thinking.clear();
    }
    pub fn status(&self) -> DoneStatus {
        if self.aborted {
            DoneStatus::Interrupted
        } else if self.error.is_some() {
            DoneStatus::Errored
        } else {
            DoneStatus::Completed
        }
    }
    pub fn map(&mut self, frame: &Value) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        match string(frame, "type") {
            "message_start" if frame["message"]["role"] == "assistant" => {
                self.text.clear();
                self.thinking.clear();
            }
            "message_update" => {
                let update = &frame["assistantMessageEvent"];
                let index = update["contentIndex"].as_u64().unwrap_or(0) as usize;
                let delta = string(update, "delta");
                match string(update, "type") {
                    "text_delta" => {
                        self.text.entry(index).or_default().push_str(delta);
                        events.push(AgentEvent::TextDelta { text: delta.into() });
                    }
                    "thinking_delta" => {
                        self.thinking.entry(index).or_default().push_str(delta);
                        events.push(AgentEvent::ReasoningDelta { text: delta.into() });
                    }
                    _ => {}
                }
            }
            "message_end" if frame["message"]["role"] == "assistant" => {
                let message = &frame["message"];
                self.error = (message["stopReason"] == "error").then(|| {
                    message["errorMessage"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("{} provider failed", self.label))
                });
                self.aborted = message["stopReason"] == "aborted";
                if let Some(content) = message["content"].as_array() {
                    for (index, part) in content.iter().enumerate() {
                        let (cache, value, reasoning) = match string(part, "type") {
                            "text" => (&mut self.text, string(part, "text"), false),
                            "thinking" => (&mut self.thinking, string(part, "thinking"), true),
                            _ => continue,
                        };
                        let previous = cache.entry(index).or_default();
                        if let Some(suffix) = value
                            .strip_prefix(previous.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            events.push(if reasoning {
                                AgentEvent::ReasoningDelta {
                                    text: suffix.into(),
                                }
                            } else {
                                AgentEvent::TextDelta {
                                    text: suffix.into(),
                                }
                            });
                        }
                        *previous = value.into();
                    }
                }
                let usage = &message["usage"];
                if usage.is_object() {
                    let n = |key| usage[key].as_u64().unwrap_or(0);
                    let input = n("input") + n("cacheRead") + n("cacheWrite");
                    events.push(AgentEvent::Usage {
                        input_tokens: input,
                        output_tokens: n("output"),
                    });
                    events.push(AgentEvent::ContextUsage {
                        tokens: Some(input + n("output")),
                        window: self.window,
                    });
                }
            }
            "tool_execution_start" => {
                let id = string(frame, "toolCallId").to_owned();
                let name = string(frame, "toolName");
                if !self.tools.contains_key(&id) {
                    let args = frame["args"].clone();
                    events.push(AgentEvent::ToolCall {
                        id: id.clone(),
                        call: tool(name, &args, self.omp),
                    });
                    self.tools.insert(id, (name.into(), args));
                }
            }
            "tool_execution_end" => {
                let id = string(frame, "toolCallId").to_owned();
                let info = self.tools.remove(&id);
                let result = &frame["result"];
                let output = result["content"].as_array().map(|items| {
                    items
                        .iter()
                        .filter_map(|v| v["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                });
                let omp = self.omp;
                let diff = info.as_ref().and_then(|(name, args)| {
                    if frame["isError"] == true {
                        return None;
                    }
                    match name.as_str() {
                        "edit" if !omp || edit_text(args, "new", omp).is_some() => Some(ToolDiff {
                            path: string(args, "path").into(),
                            old_text: Some(cap(edit_text(args, "old", omp).unwrap_or(""), 65536)),
                            new_text: cap(edit_text(args, "new", omp).unwrap_or(""), 65536),
                            start_line: None,
                            truncated: false,
                            total_additions: None,
                            total_deletions: None,
                        }),
                        "write" => Some(ToolDiff {
                            path: string(args, "path").into(),
                            old_text: None,
                            new_text: cap(string(args, "content"), 65536),
                            start_line: None,
                            truncated: false,
                            total_additions: None,
                            total_deletions: None,
                        }),
                        _ => None,
                    }
                });
                events.push(AgentEvent::ToolResult {
                    id,
                    is_error: frame["isError"].as_bool().unwrap_or(false),
                    output: output.map(|s| cap(&s, 16384)),
                    diff,
                    preview_paths: Vec::new(),
                    metadata: None,
                    image_payloads: Vec::new(),
                    exit_code: None,
                });
            }
            "compaction_end" => {
                if let Some(tokens) = frame["result"]["estimatedTokensAfter"].as_u64() {
                    events.push(AgentEvent::ContextUsage {
                        tokens: Some(tokens),
                        window: self.window,
                    });
                }
            }
            "extension_error" => {
                events.push(AgentEvent::Error {
                    message: format!("{} extension: {}", self.label, string(frame, "error")),
                });
            }
            _ => {}
        }
        events
    }
}
pub(crate) fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn cap(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.into();
    }
    let mut at = limit;
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    format!("{}\n… [truncated]", &text[..at])
}
fn edit_text<'a>(args: &'a Value, side: &str, omp: bool) -> Option<&'a str> {
    let (pi, omp_key) = if side == "old" {
        ("oldText", "old_string")
    } else {
        ("newText", "new_string")
    };
    args[pi]
        .as_str()
        .or_else(|| args[omp_key].as_str().filter(|_| omp))
}
fn tool(name: &str, args: &Value, omp: bool) -> ToolCall {
    match name {
        "bash" => ToolCall::Exec {
            command: string(args, "command").into(),
        },
        "read" => ToolCall::ReadFile {
            path: string(args, "path").into(),
        },
        "write" => ToolCall::WriteFile {
            path: string(args, "path").into(),
            content: args["content"].as_str().map(str::to_owned),
        },
        "edit" => ToolCall::EditFile {
            path: string(args, "path").into(),
            old_string: edit_text(args, "old", omp).map(str::to_owned),
            new_string: edit_text(args, "new", omp).map(str::to_owned),
        },
        "grep" => ToolCall::Search {
            pattern: string(args, "pattern").into(),
            path: args["path"].as_str().map(str::to_owned),
        },
        "find" => ToolCall::Glob {
            pattern: string(args, "pattern").into(),
        },
        "glob" if omp => ToolCall::Glob {
            pattern: string(args, "pattern").into(),
        },
        name if name.starts_with("zeron_") => ToolCall::Mcp {
            server: "zeron".into(),
            tool: name[6..].into(),
            input: Some(args.clone()),
        },
        _ => ToolCall::Unknown {
            name: name.into(),
            input: Some(args.clone()),
        },
    }
}
