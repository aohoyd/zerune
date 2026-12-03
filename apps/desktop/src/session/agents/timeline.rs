use super::{STATE, usage};
use crate::App;
use opencode_kit::model::{Assistant, Message, ModelRef, Part, ToolStatus, Transcript};
use serde_json::Value;

pub(super) fn apply(s: &mut App, id: &str, message: &str, event: &Value, now: i64) {
    let kind = event["type"].as_str().unwrap_or_default();

    if kind == "contextUsage" {
        usage::apply_context(s, id, event);
        return;
    }
    let t = s
        .transcripts
        .entry(id.to_owned())
        .or_insert_with(|| Transcript {
            session: id.to_owned(),
            messages: vec![],
        });
    if kind == "user" {
        super::attachments::restore_history(message, event);
        if !t.messages.iter().any(|m| m.id() == message) {
            t.messages.push(Message::User {
                id: message.into(),
                text: event["text"].as_str().unwrap_or_default().into(),
            });
        }
        s.kernel
            .slots
            .get_mut(&STATE)
            .options
            .insert(id.into(), event["options"].clone());
        if let Some(info) = s.sessions.iter_mut().find(|i| i.id == id) {
            info.updated = now;
            info.busy = Some(now);
            info.outcome = None;
            if info.title == info.agent
                && let Some(text) = event["text"].as_str()
            {
                let title = text
                    .lines()
                    .find(|line| !line.is_empty() && !line.starts_with("[Message from Rune chat"))
                    .unwrap_or(text);
                let title = (!title.trim().is_empty()).then_some(title)
                    .or_else(|| event["metadata"]["comments"][0]["comment"].as_str())
                    .or_else(|| event["metadata"]["comments"][0]["text"].as_str())
                    .or_else(|| event["metadata"]["attachments"][0]["name"].as_str());
                if let Some(title) = title { info.title = title.chars().take(72).collect(); }
            }
        }
        s.running.insert(id.into());
        return;
    }
    let aid = format!("{message}_assistant");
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
    let ends_current_turn = kind == "done" && t.messages.iter().rev()
        .find(|row| matches!(row, Message::User { .. }))
        .is_some_and(|row| row.id() == message);
    let Message::Assistant(a) = &mut t.messages[i] else {
        return;
    };
    match kind {
        "sessionStarted" => {
            a.agent = event["harness"].as_str().map(str::to_owned);
            a.model = Some(ModelRef {
                id: event["model"].as_str().unwrap_or_default().into(),
                provider: a.agent.clone().unwrap_or_default(),
                ..Default::default()
            });
        }
        "textDelta" => {
            if !matches!(a.parts.last(), Some(Part::Text { .. })) {
                a.parts.push(Part::Text {
                    text: String::new(),
                });
            }
            a.parts.update_last(|part| {
                if let Part::Text { text } = part { text.push_str(event["text"].as_str().unwrap_or_default()); }
            });
        }
        "reasoningDelta" => {
            if !matches!(a.parts.last(), Some(Part::Reasoning { .. })) {
                a.parts.push(Part::Reasoning {
                    text: String::new(),
                    started: now,
                    completed: None,
                });
            }
            a.parts.update_last(|part| {
                if let Part::Reasoning { text, .. } = part { text.push_str(event["text"].as_str().unwrap_or_default()); }
            });
        }
        "toolCall" => a.parts.push(Part::Tool {
            id: event["id"].as_str().unwrap_or_default().into(),
            name: event["call"]["kind"].as_str().unwrap_or("tool").into(),
            status: ToolStatus::Running,
            title: String::new(),
            input: event["call"].clone(),
            files: vec![],
            metadata: Value::Null,
        }),
        "toolResult" => {
            if let Some(index) = a.parts.iter().position(|p| matches!(p, Part::Tool { id, .. } if Some(id.as_str()) == event["id"].as_str())) {
                a.parts.update(index, |part| {
                    let Part::Tool { status, metadata, .. } = part else { return };
                *status = if event["isError"] == true {
                    ToolStatus::Error
                } else {
                    ToolStatus::Completed
                };
                *metadata = event.clone();
                });
            }
        }
        "awaitingInput" => {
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
                        custom: options.is_empty(),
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
                id: request,
                session: id.into(),
                directory: None,
                title: "Agent request".into(),
                fields,
            });
        }
        "inputResolved" => {
            clear_input(s, id);
        }
        "error" => a.error = event["message"].as_str().map(str::to_owned),
        "done" => {
            a.completed = Some(now);
            if let Some(error) = event["error"].as_str() {
                a.error = Some(error.into());
            }
            if !a.parts.iter().any(|p| matches!(p, Part::Text { .. }))
                && let Some(result) = event["result"].as_str()
            {
                a.parts.push(Part::Text {
                    text: result.to_owned(),
                });
            }
            if !ends_current_turn { return; }
            if let Some(info) = s.sessions.iter_mut().find(|info| info.id == id) {
                info.updated = now;
                info.idle = Some(now);
                info.outcome = Some(match event["status"].as_str() {
                    Some("interrupted") => "interrupted",
                    Some("errored") => "failed",
                    _ if a.error.is_some() => "failed",
                    _ => "succeeded",
                }.into());
            }
            s.running.remove(id);
            clear_input(s, id);
        }
        _ => {}
    }
}

fn clear_input(s: &mut App, id: &str) {
    let pending: Vec<_> = s
        .pending
        .iter()
        .filter(|p| p.session() == id)
        .map(|p| p.id().to_owned())
        .collect();
    for request in pending {
        s.forget(&request);
    }
}
