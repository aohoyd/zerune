mod discovery;
mod queue;
use queue::Delivery;
use std::collections::HashMap;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use tokio::sync::{mpsc, oneshot};
use zeron_harness::{CancellationToken, SteerMessage, TurnControl};
use zeron_proto::{AgentEvent, UserInputAnswer};

use crate::driver::{self, Run, Signal, Update};
use crate::store::{Store, queue::Event as QueueEvent};

#[derive(Default, Deserialize)]
struct PromptExtras {
    #[serde(default)]
    context: String,
    #[serde(default)]
    images: Vec<String>,
    metadata: Option<Value>,
}

impl PromptExtras {
    fn check_command(&self, harness: &str, text: &str) -> Result<()> {
        if harness == "codex" && !self.context.is_empty() {
            let decoded = zeron_proto::invocation::invocation_prompt(text);
            ensure!(
                !matches!(zeron_proto::invocation::leading_command(&decoded), Some(("compact" | "review", _))),
                "Codex commands cannot include attachments; send them in a separate prompt"
            );
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Envelope {
    id: Value,
    #[serde(default, rename = "queueIfBusy")]
    queue_if_busy: bool,
    #[serde(flatten)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Command {
    Start {
        session: String,
        harness: String,
        cwd: PathBuf,
        #[serde(default)]
        worktree: bool,
        base: Option<String>,
        startup: Option<String>,
        message: String,
        text: String,
        #[serde(default)]
        extras: PromptExtras,
        encoded: Option<String>,
        model: Option<String>,
        reasoning: Option<zeron_proto::ReasoningLevel>,
        access: Option<zeron_proto::AccessMode>,
        plan: Option<bool>,
    },
    Create {
        session: String,
        harness: String,
        cwd: PathBuf,
        parent: Option<String>,
        #[serde(default)]
        worktree: bool,
        base: Option<String>,
        #[serde(skip_deserializing)]
        startup: Option<String>,
    },
    List,
    DecidePlan { session: String, proposal: String, feedback: Option<String> },
    CancelReview { session: String, revision: String },
    DecideReview { session: String, revision: String, feedback: Option<String> },
    Delete {
        session: String,
    },
    Rename { session: String, title: String },
    SetArchived {
        session: String,
        archived: bool,
    },
    Shutdown,
    Options {
        harness: String,
    },
    Invocations {
        harness: String,
        cwd: PathBuf,
        session: Option<String>,
        skills: bool,
    },
    Read {
        session: String,
        #[serde(default)]
        after: i64,
    },
    Send {
        session: String,
        message: String,
        text: String,
        #[serde(default)]
        extras: PromptExtras,
        encoded: Option<String>,
        model: Option<String>,
        reasoning: Option<zeron_proto::ReasoningLevel>,
        plan: Option<bool>,
        access: Option<zeron_proto::AccessMode>,
    },
    RemoveQueued { session: String, message: String },
    SteerQueued { session: String, message: String },
    ResumeQueue { session: String, message: String },
    Stop {
        session: String,
    },
    Answer {
        session: String,
        request: String,
        answers: Vec<UserInputAnswer>,
    },
}

enum Turn {
    Replacing(Box<(Live, Run)>),
    ReplacementStopped(String),
    Running,
    Awaiting {
        request: String,
        reply: oneshot::Sender<Vec<UserInputAnswer>>,
        plan: bool,
    },
    Stopping,
    Settled(std::time::Instant),
}

enum Event {
    Replace(Box<(Live, Run)>),
    Closed,
    Ask(oneshot::Sender<Vec<UserInputAnswer>>, bool),
    Answer(String, Vec<UserInputAnswer>),
    Stop,
    Done,
    Begin,
}

enum Effect {
    Launch(Box<(Live, Run)>),
    Interrupted(String),
    None,
    Request(String),
    Answer(oneshot::Sender<Vec<UserInputAnswer>>, Vec<UserInputAnswer>),
    Interrupt,
}

fn step(state: &mut Turn, event: Event) -> Result<Effect> {
    match event {
        Event::Replace(next) if matches!(state, Turn::Settled(_)) => {
            *state = Turn::Replacing(next);
            Ok(Effect::Interrupt)
        }
        Event::Stop if let Turn::Replacing(next) = state => {
            *state = Turn::ReplacementStopped(next.0.message.clone());
            Ok(Effect::None)
        }
        Event::Closed => Ok(match std::mem::replace(state, Turn::Stopping) {
            Turn::Replacing(next) => Effect::Launch(next),
            Turn::ReplacementStopped(message) => Effect::Interrupted(message),
            _ => Effect::None,
        }),
        Event::Ask(reply, plan) if matches!(state, Turn::Running) => {
            let request = uuid::Uuid::new_v4().to_string();
            *state = Turn::Awaiting {
                request: request.clone(),
                reply, plan,
            };
            Ok(Effect::Request(request))
        }
        Event::Answer(id, answers) => {
            ensure!(
                matches!(state,Turn::Awaiting {request,..} if *request == id),
                "input request expired"
            );
            let Turn::Awaiting { reply, .. } = std::mem::replace(state, Turn::Running) else {
                unreachable!()
            };
            Ok(Effect::Answer(reply, answers))
        }
        Event::Stop if matches!(state, Turn::Running | Turn::Awaiting { .. }) => {
            *state = Turn::Stopping;
            Ok(Effect::Interrupt)
        }
        Event::Begin if matches!(state, Turn::Settled(_)) => {
            *state = Turn::Running;
            Ok(Effect::None)
        }
        Event::Done => {
            *state = Turn::Settled(std::time::Instant::now());
            Ok(Effect::None)
        }
        _ => Ok(Effect::None),
    }
}

struct Live {
    generation: String,
    proposal: crate::plan_wire::Capture,
    control: TurnControl,
    stop_in_place: bool,
    request: zeron_proto::RunRequest,
    steering: mpsc::Sender<SteerMessage>,
    message: String,
    cancel: CancellationToken,
    state: Turn,
}

struct Manager {
    path: PathBuf,
    store: Store,
    live: HashMap<String, Live>,
    signals: mpsc::UnboundedSender<Signal>,
}

impl Manager {
    fn process_commands(&mut self) -> Result<bool> {
        for live in self.live.values() {
            if matches!(live.state,Turn::Settled(at) if at.elapsed()>=std::time::Duration::from_secs(60))
                && !live.control.background_live()
            {
                live.cancel.cancel();
            }
        }

        for _ in 0..32 {
            let Some((key, line)) = self.store.next_call()? else {
                // Pending control requests, including Stop, precede automatic dispatch.
                self.dispatch_queue()?;
                break;
            };
            let response = match serde_json::from_str::<Envelope>(&line) {
                Ok(Envelope { id, command: Command::Rename { session, title }, .. }) if title.is_empty() => {
                    crate::titles::regenerate(&self.path, &self.store, &session, key, &id)?;
                    continue;
                }
                Ok(Envelope { id, command: query @ (Command::Options { .. } | Command::Invocations { .. }), .. }) => {
                    self.discover(key, id, query)?;
                    continue;
                }
                Ok(Envelope {
                    id,
                    command: Command::Shutdown,
                    ..
                }) => {
                    self.store.replied(key, json!({"id":id,"result":null}))?;
                    return Ok(false);
                }
                Ok(Envelope { id, queue_if_busy: true, command: Command::Send { session, message, .. } })
                    if self.busy(&session) || self.store.has_queued_prompt(&session)? => {
                    self.store.queue_prompt(&session, &message, &line)?;
                    json!({"id":id,"result":{"queued":true}})
                }
                Ok(Envelope { id, command, .. }) => match self.command(command) {
                    Ok(value) => json!({"id":id,"result":value}),
                    Err(error) => json!({"id":id,"error":error.to_string()}),
                },
                Err(error) => json!({"error":error.to_string()}),
            };
            self.store.replied(key, response)?;
        }

        Ok(true)
    }

    fn dispatch_queue(&mut self) -> Result<()> {
        // A follow-up waits for the current turn (packages/app/src/composer/model.ts).
        // Keep the entire wire request so attachments and command invocations survive a restart.
        for (session, message) in self.store.queued_heads()? {
            if self.busy(&session) { continue; }
            let body = self.store.queued_body(&session, &message)?;
            let envelope: Envelope = serde_json::from_str(&body)?;
            if let Err(error) = self.command(envelope.command) {
                let wire: Value = serde_json::from_str(&body)?;
                if !self.store.sent(&session, &message)? {
                    self.store.append(&session, &message, &json!({"type":"user","text":wire["text"],"metadata":wire["extras"]["metadata"]}), None)?;
                }
                self.store.append(&session, &message, &json!({"type":"done","status":"errored","error":error.to_string()}), None)?;
            }
            self.store.dequeue_prompt(&session, &message)?;
        }

        Ok(())
    }
    fn busy(&self, session: &str) -> bool {
        self.live.get(session).is_some_and(|live| !matches!(live.state, Turn::Settled(_)))
    }

    fn command(&mut self, command: Command) -> Result<Value> {
        self.deliver(command, Delivery::Normal)
    }

    fn deliver(&mut self, command: Command, delivery: Delivery) -> Result<Value> {
        match command {
            Command::DecidePlan { session, proposal, feedback } => {
                let opts = self.store.plan_options(&session, &proposal)?;
                let plan = feedback.is_some();
                self.command(Command::Send { session, message: uuid::Uuid::new_v4().to_string(),
                    text: feedback.unwrap_or_else(|| "Implement the plan.".into()), extras: Default::default(), encoded: None,
                    model: opts["model"].as_str().map(str::to_owned), reasoning: serde_json::from_value(opts["reasoning"].clone())?,
                    access: serde_json::from_value(opts["access"].clone())?, plan: Some(plan) })
            }
            Command::CancelReview { session, revision } => self.store.cancel_review(&session, &revision),
            Command::DecideReview { session, revision, feedback } => self.store.decide_review(&session, &revision, feedback),
            Command::Start {
                session,
                harness,
                cwd,
                worktree,
                base,
                startup,
                message,
                text,
                extras,
                encoded,
                model,
                reasoning,
                access,
                plan,
            } => {
                ensure!(
                    !message.is_empty() && (!text.trim().is_empty() || !extras.context.is_empty()),
                    "empty message"
                );
                extras.check_command(&harness, encoded.as_deref().unwrap_or(&text))?;
                let created = match self.store.session(&session) {
                    Ok((existing, dir, _)) => {
                        ensure!(existing == harness, "session harness mismatch");
                        json!({"session":session,"cwd":dir})
                    }
                    Err(_) => self.command(Command::Create {
                        session: session.clone(),
                        harness,
                        cwd,
                        parent: None,
                        worktree,
                        base,
                        startup,
                    })?,
                };
                self.command(Command::Send {
                    session,
                    message,
                    text,
                    extras,
                    encoded,
                    model,
                    reasoning,
                    access,
                    plan,
                })?;
                Ok(created)
            }
            Command::Create {
                session,
                harness,
                cwd,
                parent,
                worktree,
                base,
                startup,
            } => {
                ensure!(!session.is_empty(), "missing session ID");
                ensure!(
                    driver::driver(&harness)?.installed(),
                    "{harness} CLI is unavailable"
                );
                if let Some(parent) = &parent {
                    ensure!(
                        self.store.parent(parent)?.is_none(),
                        "delegation is limited to one level"
                    );
                }
                let source_checkout = worktree.then(|| cwd.clone());
                let mut checkout = cwd;
                let mut result = json!({"session":session});
                if worktree {
                    let made = crate::worktrees::create(&self.store, self.path.parent().context("missing data directory")?,
                        &format!("session/{session}"), &checkout, base.as_deref(), startup.as_deref())?;
                    checkout = PathBuf::from(made["directory"].as_str().context("missing worktree directory")?);
                    result["branch"] = made["branch"].clone();
                }
                self.store
                    .create(&session, &harness, &checkout, parent.as_deref(), source_checkout.as_deref())
                    .with_context(|| format!("could not record chat in {}", checkout.display()))?;
                result["cwd"] = json!(checkout);
                Ok(result)
            }
            Command::Shutdown | Command::Invocations { .. } | Command::Options { .. } => {
                unreachable!()
            }
            Command::Delete { session } => {
                self.store.require_owned(&session)?;
                let ids = self.store.family(&session)?;
                self.store.delete_family(&ids)?;
                for id in ids {
                    if let Some(run) = self.live.remove(&id) {
                        run.cancel.cancel();
                    }
                    if let Some(data) = self.path.parent() {
                        use sha2::{Digest, Sha256};
                        let dir = data.join("attachments").join(format!("{:x}", Sha256::digest(id.as_bytes())));
                        if let Err(error) = std::fs::remove_dir_all(dir) && error.kind() != std::io::ErrorKind::NotFound {
                            eprintln!("Rune could not remove staged attachments: {error}");
                        }
                    }
                }
                Ok(Value::Null)
            }
            Command::Rename { session, title } => self.store.rename(&session, &title),
            Command::SetArchived { session, archived } => {
                self.store.require_owned(&session)?;
                ensure!(
                    !archived
                        || self
                            .live
                            .get(&session)
                            .is_none_or(|live| matches!(live.state, Turn::Settled(_))
                            || (delivery == Delivery::Steer && matches!(live.state, Turn::Running))),
                    "session has an active turn"
                );
                self.store.append(
                    &session,
                    "",
                    &json!({"type":"archiveChanged","archived":archived}),
                    None,
                )?;
                Ok(Value::Null)
            }
            Command::List => Ok(json!(self.store.sessions()?)),
            Command::Read { session, after } => Ok(json!(self.store.events(&session, after)?)),
            Command::Send {
                session,
                message,
                text,
                extras,
                encoded,
                model,
                reasoning,
                plan,
                access,
            } => {
                ensure!(
                    !message.is_empty() && (!text.trim().is_empty() || !extras.context.is_empty()),
                    "prompt and message ID are required"
                );
                if self.store.sent(&session, &message)? {
                    return Ok(json!({"accepted":true}));
                }
                ensure!(
                    self.live
                        .get(&session)
                        .is_none_or(|live| matches!(live.state, Turn::Settled(_))),
                    "session already has an active turn"
                );
                let (id, cwd, resume) = self.store.session(&session)?;
                let harness = driver::driver(&id)?;
                ensure!(
                    harness.installed(),
                    "{} CLI is unavailable",
                    harness.display_name()
                );
                let prompt = match encoded {
                    Some(encoded) => {
                        zeron_proto::invocation::validate_harness_invocations(
                            &encoded,
                            harness.id(),
                        )
                        .map_err(anyhow::Error::msg)?;
                        zeron_proto::invocation::harness_prompt(&encoded, harness.id())
                    }
                    None => text.clone(),
                };
                let prompt = if extras.context.is_empty() {
                    prompt
                } else {
                    extras.check_command(&id, &prompt)?;
                    [prompt, extras.context].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
                };
                let mut request = driver::request(prompt, cwd, model, resume)?;
                request.harness = Some(harness.id());
                request.attachments = extras.images;
                request.reasoning = reasoning;
                request.plan = plan.unwrap_or(false);
                ensure!(
                    !request.plan || harness.supports_plan(),
                    "this harness does not support plan mode"
                );
                request.access = access.unwrap_or(zeron_proto::AccessMode::Supervised);
                ensure!(
                    harness.access_modes().contains(&request.access),
                    "unsupported approval mode"
                );
                let image_token = (id == "codex").then(|| crate::codex_images::prepare(&mut request, &self.path, &session)).flatten();
                let harness = crate::plan_wire::adapt(&id, harness, &mut request)?;
                if let Some(token) = self.live.get(&session).and_then(|live| live.request.env.get(crate::plan_wire::GATE))
                    && let Some(next) = request.env.get_mut(crate::plan_wire::GATE) { next.clone_from(token); }
                let options = json!({"model":request.model,"reasoning":reasoning,"access":request.access,"plan":request.plan});
                request.mcp = Some(zeron_proto::McpServer {
                    name: "rune".into(),
                    command: std::env::current_exe()?.to_string_lossy().into_owned(),
                    args: vec![
                        "mcp".into(),
                        self.path.to_string_lossy().into_owned(),
                        session.clone(),
                    ],
                    env: Default::default(),
                    http: None,
                });
                let reuse = self
                    .live
                    .get(&session)
                    .filter(|live| {
                        live.request.plan == request.plan
                            && live.request.env == request.env
                            && !live.steering.is_closed()
                            && !live.cancel.is_cancelled()
                    })
                    .and_then(|live| {
                        if harness.same_runtime(&live.request, &request) {
                            Some(false)
                        } else if harness.reconfigures_in_place(&live.request, &request) {
                            Some(true)
                        } else {
                            None
                        }
                    });
                if reuse.is_none()
                    && let Some(prev) = self.live.get(&session)
                {
                    ensure!(
                        !prev.control.background_live(),
                        "agent is running background work; keep its current configuration or wait for it to finish"
                    );
                }
                if request.plan
                    && let Some(mcp) = request.mcp.as_mut()
                {
                    mcp.args.push("--plan".into());
                }
                // Reserve delivery before recording the user message. A rejected steer stays queued.
                let permit = self.reserve_steer(&session, reuse)?;
                self.store.queue_event(&session, QueueEvent::Begin)?;
                self.store.append(
                    &session,
                    &message,
                    &json!({"type":"user","text":text,"options":options,"metadata":extras.metadata,
                        "imageToken":image_token,"imageInputs":request.attachments}),
                    None,
                )?;
                if let Some(reconfigure) = reuse
                    && let Some(live) = self.live.get_mut(&session)
                {
                    let steer = SteerMessage {
                        prompt: request.prompt.clone(),
                        message_id: Some(message.clone()),
                        attachments: request.attachments.clone(),
                        config: reconfigure.then(|| Box::new(request.clone())),
                    };
                    let delivered = match permit {
                        Some(permit) => { permit.send(steer); true }
                        None => live.steering.try_send(steer).is_ok(),
                    };
                    if delivered {
                        live.request = request;
                        live.message = message;
                        live.proposal = crate::plan_wire::Capture::new(&id, live.request.plan);
                        step(&mut live.state, Event::Begin)?;
                        return Ok(json!({"accepted":true}));
                    }
                }
                let (sender, steering) = mpsc::channel(8);
                let control = TurnControl::default();
                let live = Live {
                    generation: message.clone(),
                    proposal: crate::plan_wire::Capture::new(&id, request.plan),
                    control: control.clone(),
                    request: request.clone(),
                    stop_in_place: harness.stops_turn_in_place(),
                    steering: sender,
                    message: message.clone(),
                    cancel: CancellationToken::new(),
                    state: Turn::Running,
                };
                let title = crate::titles::AfterOutput::for_turn(&self.store, &self.path, &session, &message);
                let run = Run { control, steering, session: session.clone(), message, harness, request, title };
                if let Some(prev) = self.live.get_mut(&session) {
                    self.store.close_children(Some(&session))?;
                    if id == "codex" {
                        step(&mut prev.state, Event::Replace(Box::new((live, run))))?;
                        prev.cancel.cancel();
                        return Ok(json!({"accepted":true}));
                    }
                    prev.cancel.cancel();
                }
                self.launch(live, run);
                Ok(json!({"accepted":true}))
            }
            Command::RemoveQueued { session, message } => {
                self.store.dequeue_prompt(&session, &message)?;
                Ok(Value::Null)
            }
            Command::SteerQueued { session, message } => self.steer_queued(&session, &message),
            Command::ResumeQueue { session, message } => {
                self.store.queue_event(&session, QueueEvent::Resume(&message))?;
                Ok(Value::Null)
            }
            Command::Stop { session } => {
                self.store.queue_event(&session, QueueEvent::Stop)?;
                if let Some(live) = self.live.get_mut(&session)
                    && matches!(step(&mut live.state, Event::Stop)?, Effect::Interrupt)
                {
                    if live.stop_in_place {
                        live.control.stop_turn();
                    } else {
                        live.cancel.cancel();
                    }
                }
                Ok(Value::Null)
            }
            Command::Answer {
                session,
                request,
                answers,
            } => {
                let live = self.live.get_mut(&session).context("turn has ended")?;
                let approved_plan = matches!(live.state, Turn::Awaiting { plan: true, .. }) &&
                    matches!(answers.as_slice(), [answer] if answer.labels.as_slice() == ["Approve"]);
                if let Effect::Answer(reply, answers) =
                    step(&mut live.state, Event::Answer(request.clone(), answers))?
                {
                    reply
                        .send(answers)
                        .map_err(|_| anyhow::anyhow!("agent stopped waiting"))?;
                }
                self.store.append(
                    &session,
                    &live.message,
                    &json!({"type":"inputResolved","request":request,"approvedPlan":approved_plan}),
                    None,
                )?;
                Ok(Value::Null)
            }
        }
    }

    fn launch(&mut self, live: Live, run: Run) {
        let cancel = live.cancel.clone();
        self.live.insert(run.session.clone(), live);
        tokio::spawn(run.drive(cancel, self.signals.clone()));
    }

    fn signal(&mut self, signal: Signal) -> Result<()> {
        let Signal {
            session,
            message,
            update,
        } = signal;
        let Some(live) = self.live.get_mut(&session) else {
            return Ok(());
        };
        if live.generation != message {
            return Ok(());
        }
        if matches!(live.state, Turn::Replacing(_) | Turn::ReplacementStopped(_)) {
            if matches!(update, Update::Closed(_)) {
                let effect = step(&mut live.state, Event::Closed)?;
                self.live.remove(&session);
                match effect {
                    Effect::Launch(next) => {
                        let (live, run) = *next;
                        self.launch(live, run);
                    }
                    Effect::Interrupted(message) => {
                        self.store.append(&session, &message, &json!({"type":"done","status":"interrupted"}), None)?;
                    }
                    _ => unreachable!(),
                }
            }
            return Ok(());
        }
        let message = live.message.clone();
        let (body, native) = match update {
            Update::Event(mut event) => {
                if let Some(plan) = live.proposal.step(&mut event) {
                    self.store.append(&session, &message, &json!({"type":"planProposed","plan":plan}), None)?;
                }
                if matches!(event, AgentEvent::Done { .. }) {
                    // An idle Codex writer can emit another Done as it shuts down.
                    if matches!(live.state, Turn::Settled(_)) {
                        return Ok(());
                    }
                    step(&mut live.state, Event::Done)?;
                }
                driver::project(&event)?
            }

            Update::Input(questions, reply) => {
                let plan = questions.first().filter(|q| questions.len() == 1
                    && live.request.env.get(crate::plan_wire::GATE) == Some(&q.header));
                let Effect::Request(request) = step(&mut live.state, Event::Ask(reply, plan.is_some()))? else {
                    return Ok(());
                };
                (
                    match plan {
                        Some(q) => json!({"type":"planGate","request":request,"questionId":q.id,"plan":q.question}),
                        None => {
                            let claude_question = live.request.harness == Some(zeron_proto::HarnessId::ClaudeCode)
                                && !zeron_proto::is_approval(&questions);
                            let fields: Vec<_> = questions.iter().map(|q| crate::plan_wire::question_json(q, claude_question)).collect();
                            json!({"type":"awaitingInput","request":request,"questions":fields})
                        }
                    },
                    None,
                )
            }
            Update::Closed(result) => {
                let ended = self.live.remove(&session).context("missing live turn")?;
                if matches!(ended.state, Turn::Settled(_)) {
                    return self.store.close_children(Some(&session));
                }
                let status = if ended.cancel.is_cancelled() {
                    "interrupted"
                } else {
                    "errored"
                };
                (
                    json!({"type":"done","status":status,"error":result.err().map(|e|e.to_string())}),
                    None,
                )
            }
        };
        self.store
            .append(&session, &message, &body, native.as_deref())?;
        Ok(())
    }
}

pub async fn serve(path: &Path) -> Result<()> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_added_extension("lock"))?;
    lock.try_lock().context("session manager already active")?;
    let (signals, mut rx) = mpsc::unbounded_channel();
    let mut manager = Manager {
        path: path.to_path_buf(),
        store: Store::open(path)?,
        live: HashMap::new(),
        signals,
    };
    crate::store::migrate::before_daemon(&manager.store, path)?;
    manager.store.recover()?;
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(50));
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if !manager.process_commands()? {break;}
            }
            signal = rx.recv() => {
                let Some(signal) = signal else {bail!("session channel closed")};
                manager.signal(signal)?;
            }
        }
    }
    for live in manager.live.values_mut() {
        step(&mut live.state, Event::Stop)?;
        live.cancel.cancel();
    }
    while !manager.live.is_empty() {
        let signal = rx.recv().await.context("session channel closed")?;
        manager.signal(signal)?;
    }
    Ok(())
}
