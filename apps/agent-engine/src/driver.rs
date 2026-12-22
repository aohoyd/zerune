use anyhow::{Result, bail};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use zerune_harness::{
    CancellationToken, ClaudeHarness, CodexHarness, Harness, RunControls, SteerMessage, TurnControl,
};
use zerune_proto::{AgentEvent, RunRequest, UserInputAnswer, UserInputQuestion};

pub fn driver(id: &str) -> Result<Box<dyn Harness>> {
    match id {
        "opencode" => Ok(Box::new(zerune_harness::OpencodeHarness::new())),
        "codex" => Ok(Box::new(CodexHarness::new())),
        "claude-code" => Ok(Box::new(ClaudeHarness::new())),
        _ => bail!("unknown local harness {id}"),
    }
}

pub async fn catalog(id: &str) -> Result<Value> {
    let driver = driver(id)?;
    catalog_for(id, driver.as_ref()).await
}

pub async fn catalog_for(id: &str, driver: &dyn Harness) -> Result<Value> {
    use zerune_harness::{CatalogFailure, CatalogFailureCode};
    let identity = || driver.model_context().map(|ctx| ctx.map(|c| c.hash));
    let context = match identity() {
        Ok(context) => context,
        Err(error) => {
            return Ok(
                json!({"harness":id,"error":error.to_string(),"allowStale":CatalogFailure::classify(&error).allows_stale()}),
            );
        }
    };
    let result = driver.model_catalog(false).await;
    match identity() {
        Ok(after) if after != context => {
            return Ok(
                json!({"harness":id,"allowStale":false,"error":"CLI context changed during discovery"}),
            );
        }
        Err(error) => {
            return Ok(
                json!({"harness":id,"error":error.to_string(),"allowStale":CatalogFailure::classify(&error).allows_stale()}),
            );
        }
        _ => {}
    }
    let (models, source, allow_stale) = match result {
        Ok(catalog) => (catalog.models, catalog.source, true),
        Err(error) => {
            let code = CatalogFailure::classify(&error);
            if !code.allows_stale()
                && !(id == "claude-code" && code == CatalogFailureCode::AuthRequired)
            {
                return Ok(
                    json!({"harness":id,"context":context,"allowStale":false,"error":error.to_string()}),
                );
            }
            (driver.fallback_models(), "static", code.allows_stale())
        }
    };
    Ok(
        json!({"harness":id,"context":context,"models":models,"source":source,"allowStale":allow_stale,
        "plan":driver.supports_plan(),"access":driver.access_modes(),"reasoning":driver.reasoning_levels()}),
    )
}

pub async fn invocations(id: &str, cwd: &std::path::Path, skills_only: bool) -> Result<Value> {
    use std::collections::HashSet;
    use zerune_proto::invocation::Invocation;

    let harness = driver(id)?;
    let (commands, skills) = tokio::join!(
        async {
            if skills_only {
                Ok(Vec::new())
            } else {
                harness.commands_for(cwd).await
            }
        },
        harness.skills(cwd)
    );
    // The slash picker combines both catalogs, as in Zeron's chat/completions.luau.
    // Keep an available catalog usable if the other discovery call failed.
    let (commands, mut skills) = match (commands, skills) {
        (Ok(commands), Ok(skills)) => (commands, skills.unwrap_or_default()),
        (Ok(commands), Err(_)) if !commands.is_empty() => (commands, Vec::new()),
        (Err(_), Ok(Some(skills))) if skills.iter().any(|skill| skill.enabled) => {
            (Vec::new(), skills)
        }
        (Err(error), _) | (_, Err(error)) => return Err(error.into()),
    };
    skills.retain(|skill| skill.enabled);
    let aliases: HashSet<_> = skills
        .iter()
        .filter_map(|s| s.command.as_ref().map(|c| c.name.as_str()))
        .collect();
    let mut rows = Vec::new();
    for command in commands {
        if aliases.contains(command.name.as_str()) {
            continue;
        }
        let item = Invocation::Command { name: command.name };
        rows.push(json!({"name":item.name(),"link":Invocation::link(&item),"description":command.description}));
    }
    for skill in skills {
        let item = Invocation::Skill {
            name: skill.name,
            path: skill.path,
            command: skill.command,
        };
        rows.push(json!({"name":item.name(),"link":Invocation::link(&item),"description":skill.description}));
    }
    Ok(json!(rows))
}

pub enum Update {
    Event(AgentEvent),
    AsyncQuestion(Value),
    Input(
        Vec<UserInputQuestion>,
        oneshot::Sender<Vec<UserInputAnswer>>,
    ),
    Closed(Result<()>),
}

pub struct Signal {
    pub session: String,
    pub message: String,
    pub update: Update,
}

pub struct Run {
    pub seq: i64,
    pub title: crate::titles::AfterOutput,
    pub control: TurnControl,
    pub steering: mpsc::Receiver<SteerMessage>,
    pub session: String,
    pub message: String,
    pub harness: Box<dyn Harness>,
    pub request: RunRequest,
}

impl Run {
    pub async fn drive(mut self, interrupt: CancellationToken, signals: mpsc::UnboundedSender<Signal>) {
        let publish = move |update| {
            signals
                .send(Signal {
                    session: self.session.clone(),
                    message: self.message.clone(),
                    update,
                })
                .is_ok()
        };
        let ask = publish.clone();
        let persistent = self.harness.supports_steering();
        let codex = self.harness.id() == zerune_proto::HarnessId::Codex;
        let mut receipt = codex.then(|| crate::codex_model::prepare(&mut self.request)).flatten();
        let tag = codex.then(|| crate::codex_questions::prepare(&mut self.request));
        let controls = RunControls {
            realtime: None,
            execution_lease: None,
            interrupt: interrupt.clone(),
            steering: self.steering,
            turn: self.control.clone(),
            request_input: Box::new(move |questions| {
                let (tx, rx) = oneshot::channel();
                ask(Update::Input(questions, tx));
                rx
            }),
        };
        let result = async {
            let mut stream = self.harness.run(self.request, controls).await?;
            while let Some(event) = stream.next().await {
                let mut event = match event {
                    Err(error) if codex => {
                        // The producer retains its sender until app-server teardown finishes.
                        while stream.next().await.is_some() {}
                        return Err(error.into());
                    }
                    event => event?,
                };
                if matches!(event, AgentEvent::SessionStarted { .. }) && let Some(dir) = receipt.take() {
                    crate::codex_model::resolve(dir, &mut event);
                }
                if matches!(event, AgentEvent::TextDelta { .. } | AgentEvent::ToolCall { .. } | AgentEvent::Done { .. }) {
                    crate::titles::launch(self.title.step(crate::titles::Trigger::Output));
                }
                let retire = matches!(
                    event,
                    AgentEvent::Done {
                        status: zerune_proto::DoneStatus::Errored,
                        ..
                    }
                ) || (!persistent && matches!(event, AgentEvent::Done { .. }));
                let update = match tag.as_deref().and_then(|tag| crate::codex_questions::decode(tag, &event)) {
                    Some(form) => Update::AsyncQuestion(form),
                    None => Update::Event(event),
                };
                if !publish(update) || retire {
                    interrupt.cancel();
                    if codex {
                        while stream.next().await.is_some() {}
                    }
                    return Ok(());
                }
            }
            bail!("agent stream ended before it reported a turn outcome")
        }
        .await;
        crate::titles::launch(self.title.step(crate::titles::Trigger::End));
        publish(Update::Closed(result));
    }
}

pub fn request(
    text: String,
    cwd: String,
    model: Option<String>,
    resume: Option<String>,
) -> Result<RunRequest> {
    Ok(serde_json::from_value(json!({
        "prompt":text,"cwd":cwd,"model":model,"resume":resume,
        "sandbox":"workspace-write","access":"supervised"
    }))?)
}

pub fn project(event: &AgentEvent) -> Result<(Value, Option<String>)> {
    let native = match event {
        AgentEvent::SessionStarted { session_id, .. } => Some(session_id.as_str()),
        AgentEvent::Done { session_id, .. } => session_id.as_deref(),
        _ => None,
    };
    Ok((serde_json::to_value(event)?, native.map(str::to_owned)))
}
