use super::usage;
use crate::App;
use opencode_kit::model::{Assistant, Message, ModelRef, Part, ToolStatus, Transcript};
use serde_json::Value;

pub(super) fn assistant_id(message: &str) -> String {
    format!("{message}_assistant")
}

pub(super) fn outcome(status: Option<&str>, failed: bool) -> &'static str {
    match status {
        Some("interrupted") => "interrupted",
        Some("errored") => "failed",
        _ if failed => "failed",
        _ => "succeeded",
    }
}

pub(super) fn apply(s: &mut App, id: &str, message: &str, event: &Value, now: i64) {
    let kind = event["type"].as_str().unwrap_or_default();

    // A resumed journal can update a tool call in an older, packed turn.
    s.unpack_all_cold(id);
    if kind == "childrenClosed" {
        super::subagents::finish_children(s, id, &serde_json::json!({"type":"done","status":"interrupted"}), now);
        return;
    }
    if kind == "subagent" {
        super::subagents::activity(s, id, event, now);
        return;
    }
    if kind == "done" && matches!(event["status"].as_str(), Some("errored" | "interrupted")) {
        super::subagents::finish_children(s, id, event, now);
    }
    if kind == "contextUsage" {
        usage::apply_context(s, id, event);
        return;
    }
    let t = s
        .transcripts
        .entry(id.to_owned())
        .or_insert_with(|| Transcript::new(id.to_owned(), vec![]));
    if kind == "user" {
        super::attachments::restore_history(message, event);
        if !t.messages.iter().any(|m| m.id() == message) {
            // Keep the turn boundary. packages/desktop/crates/session-view/src/timeline/delivery.rs
            // skips blank prompts, so only the Questions row shows the answer.
            let text = if event["metadata"]["questionReply"] == true {
                ""
            } else {
                event["text"].as_str().unwrap_or_default()
            };
            t.messages.push(Message::User {
                id: message.into(),
                text: text.into(),
            });
        }
        if let Some(info) = s.sessions.iter_mut().find(|i| i.id == id) {
            info.updated = now;
            info.busy = opencode_kit::model::OptTimestamp::some(now);
            info.set_outcome(None);
        }
        s.running.insert(id.into());
        return;
    }
    let aid = assistant_id(message);
    let i = t
        .messages
        .iter()
        .position(|m| m.id() == aid)
        .unwrap_or_else(|| {
            t.messages.push(Message::Assistant(Assistant {
                id: aid,
                created: now,
                ..Default::default()
            }));
            t.messages.len() - 1
        });
    let current_turn = matches!(kind, "done" | "turnResumed") && (super::subagents::projected(id) || t.messages.iter().rev()
        .find(|row| matches!(row, Message::User { .. }))
        .is_some_and(|row| row.id() == message));
    let Message::Assistant(a) = &mut t.messages[i] else {
        return;
    };
    if matches!(kind, "textDelta" | "toolCall" | "done")
        && matches!(a.parts.last(), Some(Part::Reasoning { completed, .. }) if completed.is_none())
    {
        a.parts.update_last(|part| { if let Part::Reasoning { completed, .. } = part { *completed = opencode_kit::model::OptTimestamp::some(now); } });
    }
    match kind {
        "turnResumed" if current_turn => {
            a.completed = opencode_kit::model::OptTimestamp::NONE;
            s.running.insert(id.into());
            if let Some(info) = s.sessions.iter_mut().find(|info| info.id == id) {
                info.busy = opencode_kit::model::OptTimestamp::some(now);
                info.set_outcome(None);
            }
        }
        "sessionStarted" => {
            a.agent = event["harness"].as_str().map(opencode_kit::model::intern_agent);
            let raw = event["model"].as_str().unwrap_or_default();
            if event["harness"] == "opencode"
                && let Some((provider, model)) = raw.split_once('/')
            {
                // packages/app/src/composer/selection.ts uses the session's provider and model.
                let model = ModelRef {
                    provider: provider.into(),
                    id: model.into(),
                    variant: s.kernel.slots.get(&super::STATE).options.get(id)
                        .and_then(|options| options["reasoning"].as_str()).unwrap_or_default().into(),
                };
                if let Some(info) = s.sessions.iter_mut().find(|info| info.id == id) {
                    info.model = opencode_kit::model::intern_model_opt(model.clone());
                }
                a.model = opencode_kit::model::intern_model_opt(model);
            } else {
                let provider = event["harness"].as_str().unwrap_or_default();
                let model = |id: &str| opencode_kit::model::intern_model_opt(ModelRef {
                    id: id.into(),
                    provider: provider.into(),
                    ..Default::default()
                });
                // Thread metadata can recover the current picker label for older
                // journals, but cannot identify which model wrote a past reply.
                a.model = if raw.is_empty() { None } else { model(raw) };
                if matches!(provider, "codex" | "claude-code")
                    && let Some(info) = s.sessions.iter_mut().find(|info| info.id == id)
                {
                    info.model = a.model.clone().or_else(|| event["threadModel"].as_str().and_then(model));
                }
            }
        }
        "textDelta" => {
            if !matches!(a.parts.last(), Some(Part::Text { .. })) {
                a.parts.push(Part::Text {
                    text: Default::default(),
                });
            }
            a.parts.update_last(|part| {
                if let Part::Text { text } = part { text.push_str(event["text"].as_str().unwrap_or_default()); }
            });
        }
        "reasoningDelta" => {
            if !matches!(a.parts.last(), Some(Part::Reasoning { .. })) {
                a.parts.push(Part::Reasoning {
                    text: Default::default(),
                    started: now,
                    completed: opencode_kit::model::OptTimestamp::NONE,
                });
            }
            a.parts.update_last(|part| {
                if let Part::Reasoning { text, .. } = part { text.push_str(event["text"].as_str().unwrap_or_default()); }
            });
        }
        "toolCall" => {
            let Some(call_id) = event["id"].as_str() else { return };
            let call = &event["call"];
            let mut input = call.clone();
            let name = match call["kind"].as_str().unwrap_or("tool") {
                "exec" => "shell",
                "readFile" => "read",
                "writeFile" => "write",
                "editFile" => {
                    if let Some(fields) = input.as_object_mut() {
                        for (source, target) in [("old_string", "oldString"), ("new_string", "newString")] {
                            if let Some(value) = fields.remove(source) {
                                fields.insert(target.into(), value);
                            }
                        }
                    }
                    "edit"
                },
                "applyPatch" => "patch",
                "search" => "grep",
                "webFetch" => "webfetch",
                "webSearch" => "websearch",
                "unknown" => {
                    input = call["input"].clone();
                    call["name"].as_str().unwrap_or("unknown")
                },
                "mcp" => {
                    input = call["input"].clone();
                    call["tool"].as_str().unwrap_or("mcp")
                },
                other => other,
            };
            // packages/session-ui/src/timeline-next/event-row.tsx renders a subagent
            // from its description, role and child session.
            let name = if matches!(call["kind"].as_str(), Some("unknown" | "mcp"))
                && (name == "Agent" || name.starts_with("Agent: "))
            {
                if !input.is_object() { input = serde_json::json!({}); }
                if input["description"].as_str().is_none_or(str::is_empty) {
                    input["description"] = name.strip_prefix("Agent: ").map(Value::from)
                        .unwrap_or_else(|| input["prompt"].clone());
                }
                "subagent"
            } else { name };
            if let Some(index) = a.parts.iter().position(|p| matches!(p, Part::Tool(t) if t.id.as_ref() == call_id)) {
                a.parts.update(index, |part| {
                    if let Part::Tool(t) = part { t.payload = opencode_kit::model::ToolPayload::new(name, input, t.payload.metadata()); t.name = name.into(); }
                });
            } else {
                a.parts.push(Part::tool(call_id, name, ToolStatus::Running, vec![], opencode_kit::model::ToolPayload::new(name, input, Value::Null)));
            }
            if name == "subagent" && let Some(child) = event["projectedSession"].as_str() {
                super::subagents::apply(s, id, call_id, child, &serde_json::json!({"type":"spawn"}), now);
            }
        }
        "toolProgress" => {
            if event["metadata"]["toolCalls"].is_array()
                && let Some(index) = a.parts.iter().position(|p| matches!(p, Part::Tool(t)
                    if t.name.as_str() == "execute" && t.status == ToolStatus::Running
                    && Some(t.id.as_ref()) == event["id"].as_str()))
            {
                a.parts.update(index, |part| {
                    if let Part::Tool(t) = part {
                        t.payload.replace_metadata("execute", &event["metadata"]);
                    }
                });
            }
        }
        "toolResult" => {
            // OpenCode ACP reports completion of the launch immediately after its
            // background acknowledgement. The projected agent is still working.
            if event["output"].as_str().is_some_and(|text| text.starts_with("The subagent is working in the background (sessionID:"))
                && let Some(call) = event["id"].as_str()
                && let Some(child) = a.parts.iter().find_map(|part| match part {
                    Part::Tool(t) if t.id.as_ref() == call && t.name.as_str() == "subagent" => t.payload.metadata()["sessionID"].as_str().map(str::to_owned),
                    _ => None,
                })
            {
                super::subagents::apply(s, id, call, &child, &serde_json::json!({"type":"backgroundAck"}), now);
                return;
            }
            if event["isError"] == true && let Some(call) = event["id"].as_str()
                && let Some(child) = a.parts.iter().find_map(|part| match part {
                    Part::Tool(t) if t.id.as_ref() == call && t.name.as_str() == "subagent" => t.payload.metadata()["sessionID"].as_str().map(str::to_owned),
                    _ => None,
                })
            {
                let reason = event["output"].as_str().filter(|s| !s.trim().is_empty())
                    .or_else(|| event["error"].as_str().filter(|s| !s.trim().is_empty()))
                    .unwrap_or("Subagent failed to start");
                super::subagents::apply(s, id, call, &child, &serde_json::json!({"type":"done","status":"errored","error":reason}), now);
                return;
            }
            if let Some(index) = a.parts.iter().position(|p| matches!(p, Part::Tool(t) if Some(t.id.as_ref()) == event["id"].as_str())) {
                a.parts.update(index, |part| {
                    let Part::Tool(t) = part else { return };
                    let (status, payload, name) = (&mut t.status, &mut t.payload, t.name.as_str());
                    // Once the child has spoken, its own events own the spawn's outcome.
                    if name == "subagent" {
                        let metadata = payload.metadata();
                        if metadata["sessionID"].is_string() || metadata["status"] == "completed" { return; }
                    }
                    *status = if event["isError"] == true { ToolStatus::Error } else { ToolStatus::Completed };
                    // packages/core/src/session/message-updater.ts replaces progress on completion.
                    // Use the named scanner so nested tool calls and script file changes survive replay.
                    if name == "execute" {
                        let content = serde_json::json!([{"type":"text","text":event["output"]}]);
                        let error = (*status == ToolStatus::Error).then_some(&event["output"]);
                        payload.finish_call(name, Some(&event["metadata"]), error, &content);
                        return;
                    }
                    let mut metadata = event.clone();
                    if let Some(code) = event["exitCode"].as_i64() {
                        metadata["exit"] = code.into();
                    }
                    payload.update_metadata(|m| *m = metadata);
                });
            }
        }
        "awaitingInput" | "asyncQuestion" => {
            use opencode_kit::model::{Field, FieldKind, FieldOption, Pending};
            let request = event["request"].as_str().unwrap_or_default().to_owned();
            let fields = event["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|q| {
                    let options: Vec<_> = q["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(|label| FieldOption {
                            value: label.into(),
                            label: label.into(),
                            description: String::new(),
                        })
                        .collect();
                    Field {
                        key: q["id"].as_str().unwrap_or_default().into(),
                        title: q["header"].as_str().unwrap_or_default().into(),
                        description: q["question"].as_str().unwrap_or_default().into(),
                        custom: q["allowCustom"].as_bool().unwrap_or(options.is_empty()),
                        required: true,
                        min_items: None,
                        max_items: None,
                        kind: if q["multiSelect"] == true {
                            FieldKind::Multi
                        } else {
                            FieldKind::Text
                        },
                        options,
                    }
                })
                .collect();
            s.add_pending(Pending::Form {
                kind: None,
                secret: None,
                id: request,
                session: id.into(),
                directory: None,
                title: "Agent request".into(),
                fields,
            });
        }
        "inputResolved" => {
            let Some(request) = event["request"].as_str() else { return };
            // packages/desktop/crates/session-view/src/question_row.rs keeps the prompt
            // in the dock until resolution, then shows ordered answers or a dismissal.
            if let Some(answers) = event["answers"].as_array() {
                use opencode_kit::model::{ToolPayload, tool_error_metadata};
                let (status, metadata) = if answers.is_empty() {
                    (ToolStatus::Error, tool_error_metadata("The user dismissed this question"))
                } else {
                    (ToolStatus::Completed, serde_json::json!({"answers": answers}))
                };
                let input = serde_json::json!({"questions": event["questions"]});
                a.parts.push(Part::tool(request, "question", status, vec![],
                    ToolPayload::new("question", input, metadata)));
                // Older journals wrote the follow-up immediately before resolving
                // the question, using the request ID as the user message ID.
                if !answers.is_empty() && request.starts_with("codex-async-")
                    && let Some(Message::User { id, text }) = t.messages.last_mut()
                    && id == request && !text.is_blank()
                {
                    *text = Default::default();
                }
            }
            s.forget(request);
        }
        "error" => a.set_error(event["message"].as_str().map(str::to_owned)),
        "done" => {
            a.completed = opencode_kit::model::OptTimestamp::some(now);
            if let Some(error) = event["error"].as_str() {
                a.set_error(Some(error.into()));
            }
            if !a.parts.iter().any(|p| matches!(p, Part::Text { .. }))
                && let Some(result) = event["result"].as_str()
            {
                a.parts.push(Part::Text {
                    text: result.to_owned().into(),
                });
            }
            if !current_turn { return; }
            let result = outcome(event["status"].as_str(), a.error().is_some());
            if let Some(info) = s.sessions.iter_mut().find(|info| info.id == id) {
                info.updated = now;
                info.idle = opencode_kit::model::OptTimestamp::some(now);
                info.set_outcome(Some(result));
            }
            s.running.remove(id);
            // Codex's async questions are messages. Unlike RPCs they can still be
            // answered after a successful turn, including on journal replay.
            clear_input(s, id, result == "succeeded");
        }
        _ => {}
    }
}

fn clear_input(s: &mut App, id: &str, keep_async: bool) {
    let pending: Vec<_> = s
        .pending
        .iter()
        .filter(|p| p.session() == id && !(keep_async && p.id().starts_with("codex-async-")))
        .map(|p| p.id().to_owned())
        .collect();
    for request in pending {
        s.forget(&request);
    }
}
