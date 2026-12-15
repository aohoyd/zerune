//! Async questions have no waiting provider request. Route a reply as a user
//! message through the same Codex steering channel used for regular follow-ups.
use super::{Command, Manager, Turn, input::Input};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use zeron_harness::SteerMessage;
use zeron_proto::UserInputAnswer;

enum Reply {
    Dismiss,
    Steer(String),
    FollowUp(String),
}

fn reply(
    turn: Option<&Turn>,
    prompts: &[(String, String)],
    answers: &[UserInputAnswer],
) -> Result<Reply> {
    if answers.is_empty() {
        return Ok(Reply::Dismiss);
    }
    ensure!(prompts.len() == answers.len(), "incomplete question reply");
    let mut lines = Vec::with_capacity(prompts.len());
    for (id, title) in prompts {
        let answer = answers
            .iter()
            .find(|a| a.question_id == *id)
            .context("missing question reply")?;
        let [label] = answer.labels.as_slice() else {
            bail!("expected a single answer")
        };
        ensure!(!label.trim().is_empty(), "empty question reply");
        lines.push(format!("Q: {title}\nA: {label}"));
    }
    let text = lines.join("\n\n");
    match turn {
        Some(Turn::Running | Turn::Awaiting { .. }) => Ok(Reply::Steer(text)),
        None | Some(Turn::Settled(_)) => Ok(Reply::FollowUp(text)),
        _ => bail!("turn is stopping"),
    }
}

impl Manager {
    pub(super) fn answer_async(
        &mut self,
        session: &str,
        request: &str,
        answers: &[UserInputAnswer],
    ) -> Result<Value> {
        let (message, form) = self.store.async_question(session, request)?;
        let prompts = form["questions"]
            .as_array()
            .context("missing questions")?
            .iter()
            .map(|q| {
                Ok((
                    q["id"].as_str().context("missing field id")?.to_owned(),
                    q["question"]
                        .as_str()
                        .context("missing question text")?
                        .to_owned(),
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let live = self.live.get(session);
        match reply(live.map(|l| &l.state), &prompts, answers)? {
            Reply::Dismiss => {}
            Reply::Steer(prompt) => {
                // Keep the original turn and any concurrent blocking RPC intact.
                self.live[session]
                    .steering
                    .try_send(SteerMessage {
                        prompt,
                        message_id: None,
                        attachments: vec![],
                        config: None,
                    })
                    .map_err(|_| anyhow::anyhow!("Codex cannot accept a reply right now"))?;
            }
            Reply::FollowUp(text) => {
                // The CLI can already have been reaped. Resume the session with
                // its latest options and a stable message id for delivery retries.
                let opts = self.store.latest_options(session)?;
                self.command(Command::Send {
                    session: session.into(),
                    message: request.into(),
                    text,
                    boundary: None,
                    extras: super::PromptExtras {
                        metadata: Some(serde_json::json!({"questionReply": true})),
                        ..Default::default()
                    },
                    encoded: None,
                    model: opts["model"].as_str().map(str::to_owned),
                    reasoning: serde_json::from_value(opts["reasoning"].clone())?,
                    access: serde_json::from_value(opts["access"].clone())?,
                    plan: opts["plan"].as_bool(),
                })?;
            }
        }
        let resolved = Input::CodexQuestions(prompts).resolve(request, answers);
        self.store.append(session, &message, &resolved, None)?;
        Ok(Value::Null)
    }
}
