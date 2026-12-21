use super::usage;
use crate::App;
use opencode_kit::model::{Assistant, Message, ModelRef, OptTimestamp, Part, Pending, ToolStatus, Transcript};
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
    if kind == "user" {
        super::attachments::restore_history(message, event);
        s.transcript_edits.edit_or_insert(&mut s.transcripts, id, |t, _| {
            if t.contains_id(message) { return (None, ()); }
            // Keep the turn boundary. packages/desktop/crates/session-view/src/timeline/delivery.rs
            // skips blank prompts, so only the Questions row shows the answer.
            let text = if event["metadata"]["questionReply"] == true {
                ""
            } else {
                event["text"].as_str().unwrap_or_default()
            };
            let at = t.push_indexed(Message::User { id: message.into(), text: text.into() });
            (Some(at), ())
        });
        if let Some(i) = s.session_index(id) {
            s.write_session_meta_at(i, |info| {
                info.updated = now;
                info.busy = OptTimestamp::some(now);
                info.set_outcome(None);
            });
        }
        s.running.insert(id.into());
        return;
    }
    let variant = if kind == "sessionStarted" {
        s.kernel.slots.get(&super::STATE).options.get(id)
            .and_then(|options| options["reasoning"].as_str()).unwrap_or_default()
    } else { "" };
    let project = |t: &mut Transcript| {
        // The usual tail append needs no temporary ID. A resumed journal can
        // target a packed turn, so use the ID directories for everything else.
        let (i, unpacked) = if let Some(Message::Assistant(a)) = t.messages.last()
            && a.id.strip_suffix("_assistant") == Some(message)
        {
            (t.messages.len() - 1, false)
        } else {
            let aid = assistant_id(message);
            if let Some(i) = t.hot_index_of(&aid) {
                (i, false)
            } else if t.cold.contains_id(&aid) {
                if t.unpack_to_id(&aid) == 0 { return (None, None); }
                let Some(i) = t.hot_index_of(&aid) else { return (Some(0), None) };
                (i, true)
            } else {
                let i = t.push_indexed(Message::Assistant(Assistant {
                    id: aid, created: now, ..Default::default()
                }));
                (i, false)
            }
        };
        let current = matches!(kind, "done" | "turnResumed") && (super::subagents::projected(id)
            || t.prev_user_at_or_before(t.messages.len() - 1).is_some_and(|j| t.messages[j].id() == message));
        let effect = t.edit_assistant_at(i, |a| step(a, kind, event, now, current, variant)).flatten();
        // Older journals wrote the follow-up immediately before resolving the question.
        if let Some(Effect::Forget(request)) = &effect
            && event["answers"].as_array().is_some_and(|answers| !answers.is_empty())
            && request.starts_with("codex-async-")
            && let Some(Message::User { id, text }) = t.messages.last_mut()
            && id == request && !text.is_blank()
        {
            *text = Default::default();
        }
        (Some(if unpacked { 0 } else { i }), effect)
    };
    // Report intra-step edits separately so steady tokens don't wake Sessions.Changed.
    let ty = match kind {
        "textDelta" => "session.text.delta",
        "reasoningDelta" => "session.reasoning.delta",
        "toolProgress" => "session.tool.progress",
        "toolResult" if event["isError"] == true => "session.tool.failed",
        "toolResult" => "session.tool.success",
        "done" => "session.step.ended",
        _ => kind,
    };
    let running = rune::Tracked::untracked(&s.running).contains(id);
    let effect = match s.transcript_edits.edit_event(&mut s.transcripts, id, ty, event, running, project) {
        Some((effect, _)) => effect,
        None => s.transcript_edits.edit_or_insert(&mut s.transcripts, id, |t, _| project(t)),
    };
    match effect {
        Some(Effect::Resume) => {
            s.running.insert(id.into());
            if let Some(i) = s.session_index(id) {
                s.write_session_meta_at(i, |info| {
                    info.busy = OptTimestamp::some(now);
                    info.set_outcome(None);
                });
            }
        }
        Some(Effect::Model(model)) => {
            if let Some(i) = s.session_index(id) {
                s.write_session_meta_at(i, |info| info.model = model);
            }
        }
        Some(Effect::Child(call, child, body)) => super::subagents::apply(s, id, call, &child, &body, now),
        Some(Effect::Ask) => ask(s, id, event),
        Some(Effect::Forget(request)) => s.forget(request),
        Some(Effect::Done(result)) => {
            if let Some(i) = s.session_index(id) {
                s.write_session_meta_at(i, |info| {
                    info.updated = now;
                    info.idle = OptTimestamp::some(now);
                    info.set_outcome(Some(result));
                });
            }
            s.running.remove(id);
            // Codex async questions can still be answered after a successful turn.
            clear_input(s, id, result == "succeeded");
        }
        None => {}
    }
}

enum Effect<'a> {
    Resume,
    Model(Option<std::sync::Arc<ModelRef>>),
    Child(&'a str, String, Value),
    Ask,
    Forget(&'a str),
    Done(&'static str),
}

fn step<'a>(a: &mut Assistant, kind: &str, event: &'a Value, now: i64, current_turn: bool, variant: &str) -> Option<Effect<'a>> {
    if matches!(kind, "textDelta" | "toolCall" | "done")
        && matches!(a.parts.last(), Some(Part::Reasoning { completed, .. }) if completed.is_none())
    {
        a.parts.update_last(|part| { if let Part::Reasoning { completed, .. } = part { *completed = OptTimestamp::some(now); } });
    }
    match kind {
        "turnResumed" if current_turn => {
            a.completed = OptTimestamp::NONE;
            return Some(Effect::Resume);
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
                    variant: variant.into(),
                };
                a.model = opencode_kit::model::intern_model_opt(model);
                return Some(Effect::Model(a.model.clone()));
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
                if matches!(provider, "codex" | "claude-code") {
                    return Some(Effect::Model(a.model.clone().or_else(|| event["threadModel"].as_str().and_then(model))));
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
                    completed: OptTimestamp::NONE,
                });
            }
            a.parts.update_last(|part| {
                if let Part::Reasoning { text, .. } = part { text.push_str(event["text"].as_str().unwrap_or_default()); }
            });
        }
        "toolCall" => {
            let call_id = event["id"].as_str()?;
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
                return Some(Effect::Child(call_id, child.into(), serde_json::json!({"type":"spawn"})));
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
                return Some(Effect::Child(call, child, serde_json::json!({"type":"backgroundAck"})));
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
                return Some(Effect::Child(call, child, serde_json::json!({"type":"done","status":"errored","error":reason})));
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
        "awaitingInput" | "asyncQuestion" => return Some(Effect::Ask),
        "inputResolved" => {
            let request = event["request"].as_str()?;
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
            }
            return Some(Effect::Forget(request));
        }
        "error" => a.set_error(event["message"].as_str().map(str::to_owned)),
        "done" => {
            a.completed = OptTimestamp::some(now);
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
            if current_turn {
                return Some(Effect::Done(outcome(event["status"].as_str(), a.error().is_some())));
            }
        }
        _ => {}
    }
    None
}

fn ask(s: &mut App, id: &str, event: &Value) {
    use opencode_kit::model::{Field, FieldKind, FieldOption};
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
        id: request,
        session: id.into(),
        directory: None,
        title: "Agent request".into(),
        fields,
    });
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
