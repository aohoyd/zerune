mod async_question;
mod discovery;
mod input;
mod queue;
mod rewind;
mod turn;
mod turn_review;
pub(crate) use turn::MAX_PENDING_INPUTS;
use turn::{Effect, Event, Turn, step};
use input::Input;
use queue::Delivery;
use std::collections::HashMap;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use tokio::sync::mpsc;
use zerune_harness::{CancellationToken, SteerMessage, TurnControl};
use zerune_proto::{AgentEvent, UserInputAnswer};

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
            let decoded = zerune_proto::invocation::invocation_prompt(text);
            ensure!(
                !matches!(zerune_proto::invocation::leading_command(&decoded), Some(("compact" | "review", _))),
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
        reasoning: Option<zerune_proto::ReasoningLevel>,
        access: Option<zerune_proto::AccessMode>,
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
    Rewind { session: String, boundary: Option<String> },
    Fork { session: String, destination: String, before: Option<String>, title: String },
    List,
    ConfigureTurnReview { session: String, project: String, generation: i64, action: crate::store::turn_review::Event },
    SetTurnCapture { enabled: bool },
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
        boundary: Option<String>,
        session: String,
        message: String,
        text: String,
        #[serde(default)]
        extras: PromptExtras,
        encoded: Option<String>,
        model: Option<String>,
        reasoning: Option<zerune_proto::ReasoningLevel>,
        plan: Option<bool>,
        access: Option<zerune_proto::AccessMode>,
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

struct Live {
    generation: String,
    review: Option<turn_review::Ticket>,
    proposal: crate::plan_wire::Capture,
    control: TurnControl,
    stop_in_place: bool,
    request: zerune_proto::RunRequest,
    steering: mpsc::Sender<SteerMessage>,
    message: String,
    cancel: CancellationToken,
    state: Turn,
}

struct Manager {
    path: PathBuf,
    store: Store,
    live: HashMap<String, Live>,
    reviews: turn_review::Reviews,
    signals: mpsc::UnboundedSender<Signal>,
}

impl Manager {
    fn process_commands(&mut self, changes: &mut crate::journal_watch::Changes) -> Result<bool> {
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
                return Ok(true);
            };
            let response = match serde_json::from_str::<Envelope>(&line) {
                Ok(Envelope { id, command: Command::ConfigureTurnReview { session, project, generation, action }, .. }) => {
                    self.configure_turn_review(key, id, session, project, generation, action)?;
                    continue;
                }
                Ok(Envelope { id, command: Command::Rename { session, title }, .. }) if title.is_empty() => {
                    match crate::titles::regenerate(&self.path, &self.store, &session, key, &id) {
                        Ok(()) => continue,
                        Err(error) => json!({"id":id,"error":error.to_string()}),
                    }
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
                Ok(Envelope { id, command, queue_if_busy }) => match self.submit(command, queue_if_busy, &line) {
                    Ok(value) => json!({"id":id,"result":value}),
                    Err(error) => json!({"id":id,"error":error.to_string()}),
                },
                Err(error) => json!({"error":error.to_string()}),
            };
            self.store.replied(key, response)?;
        }

        changes.more(); // Continue a full command batch without waiting for another writer.
        Ok(true)
    }

    fn busy(&self, session: &str) -> bool {
        self.reviews.pending(session)
            || self.live.get(session).is_some_and(|live| !matches!(live.state, Turn::Settled(_)))
    }

    fn submit(&mut self, command: Command, queue_if_busy: bool, line: &str) -> Result<Value> {
        if queue_if_busy
            && let Command::Send { session, message, boundary: None, .. } = &command
            && (self.busy(session) || self.store.has_queued_prompt(session)?)
        {
            self.store.queue_prompt(session, message, line)?;
            return Ok(json!({"queued":true}));
        }
        self.command(command)
    }

    fn command(&mut self, command: Command) -> Result<Value> {
        self.deliver(command, Delivery::Normal)
    }

    fn deliver(&mut self, command: Command, delivery: Delivery) -> Result<Value> {
        match command {
            Command::DecidePlan { session, proposal, feedback } => {
                let opts = self.store.plan_options(&session, &proposal)?;
                let plan = feedback.is_some();
                self.command(Command::Send { boundary: None, session, message: uuid::Uuid::new_v4().to_string(),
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
                    boundary: None, session,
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
            Command::SetTurnCapture { enabled } => self.set_turn_capture(enabled),
            Command::Shutdown | Command::Invocations { .. } | Command::Options { .. } | Command::ConfigureTurnReview { .. } => {
                unreachable!()
            }
            Command::Delete { session } => {
                self.store.require_owned(&session)?;
                let ids = self.store.family(&session)?;
                self.store.delete_family(&ids)?;
                for id in ids {
                    self.drop_review(&id);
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
                    !archived || !self.busy(&session),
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
            Command::Rewind { session, boundary } => self.rewind(&session, boundary.as_deref()),
            Command::Fork { session, destination, before, title } => self.store.fork(&session, &destination, before.as_deref(), &title),
            Command::List => Ok(json!(self.store.sessions()?)),
            Command::Read { session, after } => {
                let mut rows = self.store.events(&session, after)?;
                crate::codex_model::recover(rows.iter_mut());
                Ok(Value::Array(rows))
            }
            Command::Send {
                boundary, session,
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
                    !self.reviews.pending(&session) && self.live
                        .get(&session)
                        .is_none_or(|live| {
                            matches!(live.state, Turn::Settled(_))
                                || (delivery == Delivery::Steer && matches!(live.state, Turn::Running))
                        }),
                    "session already has an active turn"
                );
                ensure!(boundary == self.store.boundary(&session)?, "The rewind position changed. Open the chat and send again.");
                let (id, cwd, mut resume) = self.store.session(&session)?;
                let history = if id == "codex" {
                    self.store.codex_open(&session, resume.as_deref(), boundary.as_deref())?
                } else { None };
                if boundary.is_some() { resume = None; }
                let harness = driver::driver(&id)?;
                ensure!(
                    harness.installed(),
                    "{} CLI is unavailable",
                    harness.display_name()
                );
                let prompt = match encoded {
                    Some(encoded) => {
                        zerune_proto::invocation::validate_harness_invocations(
                            &encoded,
                            harness.id(),
                        )
                        .map_err(anyhow::Error::msg)?;
                        zerune_proto::invocation::harness_prompt(&encoded, harness.id())
                    }
                    None => text.clone(),
                };
                let prompt = if extras.context.is_empty() {
                    prompt
                } else {
                    extras.check_command(&id, &prompt)?;
                    [prompt, extras.context].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
                };
                let prompt = if resume.is_none() && id != "codex" { self.store.fork_prompt(&session, boundary.as_deref(), prompt)? } else { prompt };
                let mut request = driver::request(prompt, cwd, model, resume)?;
                request.harness = Some(harness.id());
                request.attachments = extras.images;
                request.reasoning = reasoning;
                request.plan = plan.unwrap_or(false);
                ensure!(
                    !request.plan || harness.supports_plan(),
                    "this harness does not support plan mode"
                );
                request.access = access.unwrap_or(zerune_proto::AccessMode::Supervised);
                ensure!(
                    harness.access_modes().contains(&request.access),
                    "unsupported approval mode"
                );
                let image_token = (id == "codex").then(|| crate::codex_images::prepare(&mut request, &self.path, &session)).flatten();
                let harness = crate::plan_wire::adapt(&id, harness, &mut request)?;
                if let Some(token) = self.live.get(&session).and_then(|live| live.request.env.get(crate::plan_wire::GATE))
                    && let Some(next) = request.env.get_mut(crate::plan_wire::GATE) { next.clone_from(token); }
                let options = json!({"model":request.model,"reasoning":reasoning,"access":request.access,"plan":request.plan});
                crate::integrations::configure(&mut request, &self.path, &session, &id)?;
                let reuse = self
                    .live
                    .get(&session)
                    .filter(|live| {
                        boundary.is_none() && live.request.plan == request.plan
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
                // Reserve delivery before recording the user message. A rejected steer stays queued.
                let permit = self.reserve_steer(&session, reuse)?;
                self.store.queue_event(&session, QueueEvent::Begin)?;
                let seq = self.store.append(
                    &session,
                    &message,
                    &json!({"type":"user","rewoundFrom":boundary,"text":text,"options":options,"metadata":extras.metadata,
                        "imageToken":image_token,"imageInputs":request.attachments}),
                    None,
                )?;
                if let Some(permit) = permit {
                    let live = self.live.get_mut(&session).context("turn has ended")?;
                    permit.send(queue::steer(&request, &message, reuse == Some(true)));
                    live.request = request;
                    live.message = message;
                    live.proposal = crate::plan_wire::Capture::new(&id, live.request.plan);
                    return Ok(json!({"accepted":true}));
                }
                let (sender, steering) = mpsc::channel(8);
                let control = TurnControl::default();
                let live = Live {
                    generation: message.clone(),
                    review: None,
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
                // One-time initialization belongs only to the launched transport.
                // Keep it out of the live configuration used for steer/reuse.
                if id == "codex" {
                    request.env.insert(crate::codex_history::ENV.into(), serde_json::to_string(&history)?);
                }
                let run = Run { seq, control, steering, session: session.clone(), message, harness, request, title };
                if reuse.is_none() && let Some(prev) = self.live.get_mut(&session) {
                    self.store.close_children(Some(&session))?;
                    if id == "codex" {
                        step(&mut prev.state, Event::Replace(Box::new((live, run))))?;
                        prev.cancel.cancel();
                        return Ok(json!({"accepted":true}));
                    }
                    prev.cancel.cancel();
                }
                self.prepare_run(Box::new((live, run)), reuse);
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
                self.stop_pending(&session)?;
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
                if request.starts_with("codex-async-") {
                    return self.answer_async(&session, &request, &answers);
                }
                let live = self.live.get_mut(&session).context("turn has ended")?;
                if let Effect::Answer(reply, answers, resolved) =
                    step(&mut live.state, Event::Answer(request, answers))?
                {
                    let delivered = reply.send(answers).is_ok();
                    let event = if delivered { resolved } else {
                        json!({"type":"inputResolved","request":resolved["request"],"approvedPlan":false})
                    };
                    if let Err(error) = self.store.append(&session, &live.message, &event, None) {
                        self.fail_turn(&session, "resolve input", &error);
                        return Err(error);
                    }
                    ensure!(delivered, "agent stopped waiting");
                }
                Ok(Value::Null)
            }
        }
    }

    fn launch(&mut self, live: Live, run: Run) {
        let cancel = live.cancel.clone();
        self.live.insert(run.session.clone(), live);
        tokio::spawn(run.drive(cancel, self.signals.clone()));
    }

    fn signal(&mut self, signal: Signal) {
        let Signal { session, message, update } = signal;
        let operation = match &update {
            Update::Event(AgentEvent::Subagent { .. }) => "subagent",
            Update::Event(_) => "event",
            Update::Input(..) => "input",
            Update::AsyncQuestion(_) => "async question",
            Update::Closed(_) => "close",
        };
        if let Err(error) = self.apply_signal(&session, &message, update) {
            self.fail_turn(&session, operation, &error);
        }
    }

    fn fail_turn(&mut self, session: &str, operation: &'static str, error: &anyhow::Error) {
        crate::diagnostics::failure(&self.path, operation, error);
        let _ = self.stop_pending(session);
        let Some(live) = self.live.remove(session) else { return };
        live.cancel.cancel();
        // Detach this generation before the driver sends its final events. Never
        // advance a queued prompt automatically after a failed journal write.
        let done = json!({"type":"done","status":"errored",
            "error":"Could not record an agent event. Check the local session journal."});
        self.park_queue(session);
        match self.store.append(session, &live.message, &done, None) {
            Ok(seq) => self.abandon_review(session, seq),
            Err(e) => {
                self.drop_review(session);
                crate::diagnostics::failure(&self.path, "record failure", &e);
            }
        }
    }

    fn apply_signal(&mut self, session: &str, generation: &str, update: Update) -> Result<()> {
        let Some(live) = self.live.get_mut(session) else {
            return Ok(());
        };
        if live.generation != generation {
            return Ok(());
        }
        if matches!(live.state, Turn::Replacing(_) | Turn::ReplacementStopped(_) | Turn::InputRejected(_)) {
            if matches!(update, Update::Closed(_)) {
                let effect = step(&mut live.state, Event::Closed)?;
                self.live.remove(session);
                match effect {
                    Effect::Launch(next) => {
                        self.prepare_run(next, None);
                    }
                    Effect::Interrupted(message) => {
                        self.store.append(session, &message, &json!({"type":"done","status":"interrupted"}), None)?;
                    }
                    Effect::Rejected(seq) => {
                        self.end_review(session, seq);
                        self.store.close_children(Some(session))?;
                    }
                    Effect::None => self.store.close_children(Some(session))?,
                    _ => unreachable!(),
                }
            }
            return Ok(());
        }
        let closed = matches!(update, Update::Closed(_));
        let message = &live.message;
        let (body, native) = match update {
            // Codex retries a steer racing completion as a new turn.
            Update::Event(AgentEvent::Steered { .. }) if matches!(live.state, Turn::Settled(_))
                && live.request.harness == Some(zerune_proto::HarnessId::Codex) => {
                step(&mut live.state, Event::Begin)?;
                live.proposal = crate::plan_wire::Capture::new("codex", live.request.plan);
                (json!({"type":"turnResumed"}), None)
            }
            Update::Event(mut event) => {
                if let Some(plan) = live.proposal.step(&mut event) {
                    self.store.append(session, message, &json!({"type":"planProposed","plan":plan}), None)?;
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

            // An async message leaves the turn free to work and to ask a blocking RPC.
            Update::AsyncQuestion(form) => (form, None),
            Update::Input(questions, reply) => {
                if self.store.workspace_child(session)? {
                    if matches!(live.state, Turn::Running | Turn::Awaiting(_)) {
                        live.cancel.cancel();
                        let _ = reply.send(Vec::new());
                        let seq = self.store.append(session, message, &json!({
                            "type":"done", "status":"errored",
                            "error":"This turn needs interactive input or approval. Start it in Rune desktop to answer questions and review requests."
                        }), None)?;
                        step(&mut live.state, Event::RejectInput(seq))?;
                    }
                    return Ok(());
                }
                let plan = questions.first().filter(|q| questions.len() == 1
                    && live.request.env.get(crate::plan_wire::GATE) == Some(&q.header));
                let input = match plan {
                    Some(_) => Input::Plan,
                    None => Input::form(live.request.harness, &questions),
                };
                let request = match step(&mut live.state, Event::Ask(reply, input))? {
                    Effect::Request(id) => id,
                    Effect::Decline(reply) => {
                        let _ = reply.send(Vec::new());
                        return Ok(());
                    }
                    _ => return Ok(()),
                };
                (
                    match plan {
                        Some(q) => json!({"type":"planGate","request":request,"questionId":q.id,"plan":q.question}),
                        None => {
                            let claude_question = live.request.harness == Some(zerune_proto::HarnessId::ClaudeCode)
                                && !zerune_proto::is_approval(&questions);
                            let fields: Vec<_> = questions.iter().map(|q| crate::plan_wire::question_json(q, claude_question)).collect();
                            json!({"type":"awaitingInput","request":request,"questions":fields})
                        }
                    },
                    None,
                )
            }
            Update::Closed(result) => {
                if matches!(live.state, Turn::Settled(_)) {
                    self.live.remove(session);
                    return self.store.close_children(Some(session));
                }
                let status = if live.cancel.is_cancelled() {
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
        let seq = self.store.append(session, message, &body, native.as_deref())?;
        if body["type"] == "turnResumed" {
            let ticket = live.review.clone();
            self.resumed_review(session, seq, ticket);
        } else if body["type"] == "done" {
            self.end_review(session, seq);
        }
        if closed {
            self.live.remove(session);
        }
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
        reviews: Default::default(),
        signals,
    };
    crate::store::migrate::before_daemon(&manager.store, path)?;
    manager.store.recover()?;
    manager.recover_reviews();
    let mut changes = crate::journal_watch::Changes::new(path);
    loop {
        tokio::select! {
            _ = changes.wait() => {
                if !manager.process_commands(&mut changes)? {break;}
            }
            Some(reply) = manager.reviews.jobs.join_next() => {
                manager.review_reply(reply);
                changes.more(); // Finishing a capture can unblock a queued prompt.
            }
            signal = rx.recv() => {
                let Some(signal) = signal else {bail!("session channel closed")};
                if matches!(signal.update, Update::Closed(_) | Update::Event(AgentEvent::Done { .. })) {
                    changes.more();
                }
                manager.signal(signal);
            }
        }
    }
    manager.stop_preparing()?;
    for live in manager.live.values_mut() {
        step(&mut live.state, Event::Stop)?;
        live.cancel.cancel();
    }
    while !manager.live.is_empty() || !manager.reviews.jobs.is_empty() {
        tokio::select! {
            Some(reply) = manager.reviews.jobs.join_next() => manager.review_reply(reply),
            signal = rx.recv() => manager.signal(signal.context("session channel closed")?),
        }
    }
    Ok(())
}
