//! A title is an independent, read-only harness run. Its events never enter the coding turn.
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use futures::StreamExt;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use zerune_harness::{CancellationToken, RunControls};
use zerune_proto::{AgentEvent, DoneStatus, ReasoningLevel, SandboxLevel};

use crate::{driver, store::Store};

pub struct Request {
    pub session: String,
    pub harness: String,
    pub revision: i64,
    pub prompt: Prompt,
}

pub enum Prompt {
    Initial(String),
    Regenerate { original: String, recent: Value, current: String },
}

pub enum AfterOutput {
    Waiting(PathBuf, Request),
    Inactive,
}

pub enum Trigger {
    Output,
    End,
}

impl AfterOutput {
    pub fn for_turn(store: &Store, path: &Path, session: &str, message: &str) -> Self {
        match store.title_request(session, Some(message)) {
            Ok(Some(request)) => Self::Waiting(path.into(), request),
            _ => Self::Inactive,
        }
    }

    pub fn step(&mut self, event: Trigger) -> Option<(PathBuf, Request)> {
        match (event, std::mem::replace(self, Self::Inactive)) {
            (Trigger::Output | Trigger::End, Self::Waiting(path, request)) => Some((path, request)),
            (_, Self::Inactive) => None,
        }
    }
}

pub fn launch(effect: Option<(PathBuf, Request)>) {
    if let Some((path, request)) = effect {
        tokio::spawn(async move {
            let _ = generate(&path, request).await;
        });
    }
}

/// The desktop awaits the same asynchronous acknowledgement as the OpenCode regenerate command
/// (packages/app/src/session/commands/regenerate-title-machine.ts).
pub fn regenerate(path: &Path, store: &Store, session: &str, key: i64, id: &Value) -> Result<()> {
    let request = match store.title_request(session, None)? {
        Some(request) => request,
        None => {
            return store.replied(
                key,
                json!({"id":id,"error":"This session has no title request available"}),
            );
        }
    };
    store.replied(key, json!({"pending":true}))?;
    let (path, id) = (path.to_owned(), id.clone());
    tokio::spawn(async move {
        let result = generate(&path, request).await;
        if let Ok(store) = Store::open(&path) {
            let response = match result {
                Ok(()) => json!({"id":id,"result":null}),
                Err(error) => json!({"id":id,"error":error.to_string()}),
            };
            let _ = store.replied(key, response);
        }
    });
    Ok(())
}

async fn generate(path: &Path, request: Request) -> Result<()> {
    let title = tokio::time::timeout(Duration::from_secs(45), run(&request))
        .await
        .context("Title generation timed out")??;
    Store::open(path)?.finish_title(&request, &title)
}

async fn run(job: &Request) -> Result<String> {
    let driver = driver::driver(&job.harness)?;
    let family = match job.harness.as_str() {
        "codex" => "luna",
        "claude-code" => "haiku",
        _ => bail!("Unsupported title harness"),
    };
    let models = driver.model_catalog(false).await?.models;
    let model = models
        .into_iter()
        .find(|model| {
            model
                .id
                .to_ascii_lowercase()
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word == family)
        })
        .with_context(|| format!("No {family} model available for session titles"))?;
    let scratch = tempfile::tempdir()?;
    let instructions = zerune_harness::TITLE_INSTRUCTIONS;
    let prompt = match &job.prompt {
        Prompt::Initial(text) => format!(
            "{instructions}\n\nSession request (JSON string):\n{}",
            serde_json::to_string(text)?
        ),
        // packages/core/src/session/title.ts conversationPrompt
        Prompt::Regenerate { original, recent, current } => format!(
            "{instructions}\n\nOriginal request (JSON): {}\nRecent conversation (JSON): {recent}\n\
             Current title (JSON): {}\nReply with only a different title for the conversation so far.",
            serde_json::to_string(original)?,
            serde_json::to_string(current)?
        ),
    };
    let mut request = driver::request(
        prompt,
        scratch.path().to_string_lossy().into_owned(),
        Some(model.id),
        None,
    )?;
    request.sandbox = SandboxLevel::ReadOnly;
    request.reasoning = model
        .reasoning_levels
        .contains(&ReasoningLevel::Minimal)
        .then_some(ReasoningLevel::Minimal);
    let (_sender, steering) = mpsc::channel(1);
    let interrupt = CancellationToken::new();
    let _stop = interrupt.clone().drop_guard();
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        steering,
        interrupt,
        turn: Default::default(),
        request_input: Box::new(|_| {
            let (sender, receiver) = oneshot::channel();
            let _ = sender.send(Vec::new());
            receiver
        }),
    };
    let mut stream = driver.run_title(request, controls).await?;
    let mut text = String::new();
    while let Some(event) = stream.next().await {
        match event? {
            AgentEvent::TextDelta { text: part } => {
                ensure!(
                    text.len().saturating_add(part.len()) <= 1024,
                    "Title response too long"
                );
                text.push_str(&part);
            }
            AgentEvent::Done {
                status: DoneStatus::Completed,
                ..
            } => {
                let line = text
                    .trim()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim_matches(|c| matches!(c, '"' | '\'' | '#' | '`' | ' '))
                    .trim();
                ensure!(!line.is_empty(), "Empty title response");
                return Ok(line.chars().take(60).collect());
            }
            AgentEvent::ToolCall { .. } | AgentEvent::Done { .. } | AgentEvent::Error { .. } => {
                bail!("Title generation failed")
            }
            _ => {}
        }
    }
    bail!("Title generation ended without a title")
}
