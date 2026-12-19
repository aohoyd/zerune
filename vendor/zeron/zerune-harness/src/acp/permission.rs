use serde_json::{Value, json};
use zerune_proto::{AccessMode, ToolCall, UserInputQuestion};

use crate::approval::{self, Action};

fn action(params: &Value) -> Option<Action> {
    match params["toolCall"]["kind"].as_str() {
        Some("read" | "search" | "think") => None,
        Some("edit" | "delete" | "move") => Some(Action::Edit),
        _ => Some(Action::Other),
    }
}

pub(super) fn allowed_without_asking(access: AccessMode, params: &Value) -> bool {
    if access == AccessMode::Auto {
        return false;
    }
    action(params).is_none_or(|action| approval::allowed_without_asking(access, action))
}

pub(super) fn outcome(options: &[Value], allow: bool) -> Value {
    let kinds: &[&str] = if allow {
        &["allow_once"]
    } else {
        &["reject_once", "reject_always"]
    };
    let option = kinds
        .iter()
        .find_map(|kind| options.iter().find(|o| o["kind"] == *kind))
        .and_then(|o| o["optionId"].as_str());
    match option {
        Some(id) => json!({ "outcome": { "outcome": "selected", "optionId": id } }),
        None => json!({ "outcome": { "outcome": "cancelled" } }),
    }
}

pub(super) const REVIEW_NOTE: &str = " Auto review flagged this: ";

const REVIEW_REASON_MAX: usize = 300;

fn review_reason(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let capped = match flat.char_indices().nth(REVIEW_REASON_MAX) {
        Some((at, _)) => format!("{}…", flat[..at].trim_end()),
        None => flat,
    };
    capped.trim_end_matches(['.', '!', '?']).to_owned()
}

pub(super) fn question(agent: &str, params: &Value) -> UserInputQuestion {
    let mut question = base_question(agent, params);
    let reason = review_reason(
        params["_meta"]["autoReview"]["explanation"]
            .as_str()
            .unwrap_or_default(),
    );
    if !reason.is_empty() {
        let asked = question.question.trim_end_matches(" Allow it?");
        question.question = format!("{asked}{REVIEW_NOTE}{reason}. Allow it?");
        question.note = Some(reason);
    }
    question
}

fn base_question(agent: &str, params: &Value) -> UserInputQuestion {
    let tool = &params["toolCall"];
    match super::normalize::typed_call(tool) {
        ToolCall::Exec { command } if !command.is_empty() => approval::command(agent, &command),
        ToolCall::EditFile { path, .. } | ToolCall::WriteFile { path, .. } => {
            approval::edit(agent, &[&path])
        }
        ToolCall::ApplyPatch { path } => approval::edit(agent, &Vec::from_iter(path.as_deref())),
        _ => {
            let title = tool["title"].as_str().map(str::trim).unwrap_or_default();
            let kind = tool["kind"].as_str().unwrap_or_default();
            match (title, action(params)) {
                ("", Some(Action::Edit)) => approval::edit(agent, &[]),
                ("", _) if kind == "execute" => approval::command(agent, ""),
                ("", _) => approval::tool(agent, "a tool", None),
                (title, _) => approval::tool(agent, title, None),
            }
        }
    }
}
