use std::path::Path;
use std::time::Duration;

use futures::StreamExt;
use futures::stream::{self, BoxStream};
use serde_json::Value;
use zerune_proto::AgentEvent;

use crate::HarnessError;

const REFUSAL: &str = "Verify your account to continue";

const LOAD_CODE_ASSIST: &str = "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ineligible {
    pub reason: String,
    pub url: String,
}

pub(crate) fn ineligible(reply: &Value) -> Option<Ineligible> {
    reply.get("ineligibleTiers")?.as_array()?.iter().find_map(|tier| {
        let url = tier.get("validationUrl")?.as_str()?.trim();
        if !url.starts_with("https://") {
            return None;
        }
        let reason = tier
            .get("reasonMessage")
            .or_else(|| tier.get("validationErrorMessage"))
            .and_then(Value::as_str)
            .unwrap_or(REFUSAL)
            .trim()
            .to_owned();
        Some(Ineligible { reason, url: url.to_owned() })
    })
}

pub(crate) fn message(ineligible: &Ineligible) -> String {
    format!(
        "Google hasn't cleared this account for Antigravity yet (Gemini on the web doesn't ask): {} \
         Verify it at {}, then send again.",
        ineligible.reason.replace("\n\n", " "),
        ineligible.url
    )
}

fn token_in(home: &Path) -> Option<String> {
    let dir = home.join("antigravity-acp");
    let valid_token = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty() && *t != "expired")
            .map(str::to_owned)
    };
    if let Ok(bytes) = std::fs::read(dir.join("antigravity-oauth-token"))
        && let Ok(doc) = serde_json::from_slice::<Value>(&bytes)
        && let Some(token) = valid_token(doc.pointer("/token/access_token"))
    {
        return Some(token);
    }
    let bytes = std::fs::read(dir.join("acp_token.json")).ok()?;
    let token = serde_json::from_slice::<Value>(&bytes).ok()?;
    valid_token(token.get("token")).or_else(|| valid_token(token.get("access_token")))
}

async fn ask(token: &str) -> Option<Ineligible> {
    let reply = reqwest::Client::new()
        .post(LOAD_CODE_ASSIST)
        .bearer_auth(token)
        .json(&serde_json::json!({ "metadata": { "ideType": "ANTIGRAVITY", "pluginType": "GEMINI" } }))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?
        .json::<Value>()
        .await
        .ok()?;
    ineligible(&reply)
}

pub(crate) fn explain_refusals(
    events: BoxStream<'static, Result<AgentEvent, HarnessError>>,
    home: Option<std::path::PathBuf>,
) -> BoxStream<'static, Result<AgentEvent, HarnessError>> {
    stream::unfold(
        (events, String::new(), false),
        move |(mut events, mut turn_text, mut said)| {
            let home = home.clone();
            async move {
                let event = events.next().await?;
                let mut out = vec![];
                match &event {
                    Ok(AgentEvent::TextDelta { text }) => {
                        if turn_text.len() < 4096 {
                            turn_text.push_str(text);
                        }
                    }
                    Ok(AgentEvent::Error { message: msg }) => {
                        if msg.contains(REFUSAL) && !said {
                            let token = home.as_deref().and_then(token_in);
                            if let Some(found) = match token {
                                Some(token) => ask(&token).await,
                                None => None,
                            } {
                                said = true;
                                out.push(Ok(AgentEvent::Error { message: message(&found) }));
                            }
                        }
                    }
                    Ok(AgentEvent::Done { error, .. }) => {
                        let refused = turn_text.contains(REFUSAL)
                            || error.as_deref().is_some_and(|e| e.contains(REFUSAL));
                        if refused && !said {
                            let token = home.as_deref().and_then(token_in);
                            if let Some(found) = match token {
                                Some(token) => ask(&token).await,
                                None => None,
                            } {
                                said = true;
                                out.push(Ok(AgentEvent::Error { message: message(&found) }));
                            }
                        }
                        turn_text.clear();
                    }
                    _ => {}
                }
                out.push(event);
                Some((stream::iter(out), (events, turn_text, said)))
            }
        },
    )
    .flatten()
    .boxed()
}
