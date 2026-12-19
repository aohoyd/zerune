use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use super::{RequestInputFn, UserInputAnswer, item_type, new_message_id, prompt_input};

const GRACE: Duration = Duration::from_secs(30);
const WAKE_WINDOW: Duration = Duration::from_secs(120);
const CONTINUE: &str = "Continue";

type ResumePath = watch::Receiver<(Option<Instant>, bool)>;

// Owned by one app-server loop. Replacing it drops any outstanding input
// receiver, which withdraws the question through the engine's input bridge.
pub(super) struct Recovery {
    path: Option<ResumePath>,
    turn: String,
    progress: Instant,
    tools: HashSet<String>,
    pending: Option<Pending>,
    offered: bool,
}

pub(super) enum Action {
    Offer,
    Continue,
    Cancel,
}

struct Pending {
    wake: Instant,
    deadline: Option<Instant>,
    answer: Option<(String, oneshot::Receiver<Vec<UserInputAnswer>>)>,
}

impl Recovery {
    pub(super) fn new(path: Option<ResumePath>) -> Self {
        Self {
            path,
            turn: String::new(),
            progress: Instant::now(),
            tools: HashSet::new(),
            pending: None,
            offered: false,
        }
    }

    pub(super) fn started(&mut self, id: &str) {
        if self.turn != id {
            *self = Self::new(self.path.take());
            self.turn = id.into();
        }
    }

    pub(super) fn progress(&mut self) {
        self.progress = Instant::now();
        self.pending = None;
    }

    pub(super) fn notification(&mut self, method: &str, params: &Value, thread: &str) {
        let Some(path) = self.path.as_mut() else {
            return;
        };
        if self.turn.is_empty() {
            return;
        }
        if method == "error" {
            if params["threadId"] != thread || params["turnId"] != self.turn {
                return;
            }
            if !disconnected(params) {
                self.progress();
                return;
            }
            if self.offered || self.pending.is_some() || !self.tools.is_empty() {
                return;
            }
            let (wake, online) = *path.borrow_and_update();
            if let Some(wake) = wake.filter(|at| *at > self.progress && at.elapsed() <= WAKE_WINDOW)
            {
                self.pending = Some(Pending {
                    wake,
                    deadline: online.then(|| Instant::now() + GRACE),
                    answer: None,
                });
            }
        } else if method.starts_with("item/")
            || method.starts_with("turn/")
            || method == "thread/tokenUsage/updated"
        {
            self.progress();
            let item = &params["item"];
            if let Some(id) = item["id"].as_str() {
                match method {
                    "item/started"
                        if !matches!(
                            item_type(item),
                            "agentMessage" | "reasoning" | "plan" | "userMessage"
                        ) =>
                    {
                        self.tools.insert(id.to_owned());
                    }
                    "item/completed" => {
                        self.tools.remove(id);
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    // Keep deadlines and the answer receiver across select! cancellations.
    pub(super) async fn ready(&mut self) -> Action {
        let pending = self.pending.as_mut().unwrap();
        let path = self.path.as_mut().unwrap();
        if let Some((id, rx)) = &mut pending.answer {
            return tokio::select! {
                biased;
                _ = path.changed() => Action::Cancel,
                answers = rx => match answers.as_deref() {
                    Ok([answer]) if answer.question_id == *id && answer.labels == [crate::approval::ALLOW] => Action::Continue,
                    _ => Action::Cancel,
                }
            };
        }
        let expires = pending.wake + WAKE_WINDOW + GRACE;
        loop {
            tokio::select! {
                biased;
                changed = path.changed() => {
                    let (wake, online) = *path.borrow_and_update();
                    if changed.is_err() || wake != Some(pending.wake) {
                        return Action::Cancel;
                    }
                    pending.deadline = online.then(|| Instant::now() + GRACE);
                }
                _ = tokio::time::sleep_until(expires) => return Action::Cancel,
                _ = tokio::time::sleep_until(pending.deadline.unwrap_or(expires)) => return Action::Offer,
            }
        }
    }

    pub(super) fn act(
        &mut self,
        action: Action,
        thread: &str,
        active: Option<&str>,
        input: &RequestInputFn,
    ) -> Option<Value> {
        let mut pending = self.pending.take()?;
        let path = self.path.as_ref()?;
        if active != Some(&self.turn) || !path.borrow().1 || path.has_changed().unwrap_or(true) {
            return None;
        }
        if matches!(action, Action::Cancel) {
            return None;
        }
        if matches!(action, Action::Offer) {
            self.offered = true;
            // Always require an explicit click, even under FullAccess.
            let question = crate::approval::question(
                "Approve sending Continue",
                format!(
                    "Codex is reconnecting after sleep. Send “{CONTINUE}” to this turn? Deny to keep waiting."
                ),
            );
            let id = question.id.clone();
            let rx = input(vec![question]);
            pending.answer = Some((id, rx));
            self.pending = Some(pending);
            return None;
        }
        // The approval records the exact text in the chat.
        Some(json!({
            "threadId": thread,
            "expectedTurnId": self.turn,
            "clientUserMessageId": new_message_id(),
            "input": prompt_input(CONTINUE),
        }))
    }
}

fn disconnected(params: &Value) -> bool {
    if params["willRetry"] != true {
        return false;
    }
    let error = &params["error"];
    let info = &error["codexErrorInfo"];
    if !info.is_null() && info != "other" {
        return [
            "responseStreamDisconnected",
            "responseStreamConnectionFailed",
            "httpConnectionFailed",
        ]
        .iter()
        .any(|key| info[*key].is_object() && info[*key]["httpStatusCode"].is_null());
    }
    ["message", "additionalDetails"].iter().any(|key| {
        error[*key].as_str().is_some_and(|text| {
            let text = text.to_ascii_lowercase();
            text.contains("connection reset by peer")
                || text.contains("stream disconnected before completion")
        })
    })
}
