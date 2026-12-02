use std::collections::HashMap;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};

use tokio::sync::{mpsc, oneshot};
use zeron_harness::{CancellationToken, SteerMessage, TurnControl};
use zeron_proto::{AgentEvent, UserInputAnswer};

use crate::driver::{self, Run, Signal, Update};
use crate::store::Store;

#[derive(Deserialize)]
struct Envelope {
    id: Value,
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
        message: String,
        text: String,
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
    },
    List,
    Delete {
        session: String,
    },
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
        encoded: Option<String>,
        model: Option<String>,
        reasoning: Option<zeron_proto::ReasoningLevel>,
        plan: Option<bool>,
        access: Option<zeron_proto::AccessMode>,
    },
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
    Running,
    Awaiting {
        request: String,
        reply: oneshot::Sender<Vec<UserInputAnswer>>,
    },
    Stopping,
    Settled(std::time::Instant),
}

enum Event {
    Ask(oneshot::Sender<Vec<UserInputAnswer>>),
    Answer(String, Vec<UserInputAnswer>),
    Stop,
    Done,
    Begin,
}

enum Effect {
    None,
    Request(String),
    Answer(oneshot::Sender<Vec<UserInputAnswer>>, Vec<UserInputAnswer>),
    Interrupt,
}

fn step(state: &mut Turn, event: Event) -> Result<Effect> {
    match event {
        Event::Ask(reply) if matches!(state, Turn::Running) => {
            let request = uuid::Uuid::new_v4().to_string();
            *state = Turn::Awaiting {
                request: request.clone(),
                reply,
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
                break;
            };
            let response = match serde_json::from_str::<Envelope>(&line) {
                Ok(Envelope {
                    id,
                    command: query @ (Command::Options { .. } | Command::Invocations { .. }),
                }) => {
                    self.store.replied(key, json!({"pending":true}))?;
                    let path = self.path.clone();
                    tokio::spawn(async move {
                        let result = match query {
                            Command::Options { harness } => driver::catalog(&harness).await,
                            Command::Invocations {
                                harness,
                                cwd,
                                session,
                                skills,
                            } => {
                                let target = match session {
                                    Some(id) => Store::open(&path)
                                        .and_then(|store| store.session(&id))
                                        .map(|(h, dir, _)| (h, PathBuf::from(dir))),
                                    None => Ok((harness, cwd)),
                                };
                                match target {
                                    Ok((h, dir)) => driver::invocations(&h, &dir, skills).await,
                                    Err(error) => Err(error),
                                }
                            }
                            _ => unreachable!(),
                        };
                        if let Ok(store) = Store::open(&path) {
                            let response = match result {
                                Ok(result) => json!({"id":id,"result":result}),
                                Err(e) => json!({"id":id,"error":e.to_string()}),
                            };
                            let _ = store.replied(key, response);
                        }
                    });
                    continue;
                }
                Ok(Envelope {
                    id,
                    command: Command::Shutdown,
                }) => {
                    self.store.replied(key, json!({"id":id,"result":null}))?;
                    return Ok(false);
                }
                Ok(Envelope { id, command }) => match self.command(command) {
                    Ok(value) => json!({"id":id,"result":value}),
                    Err(error) => json!({"id":id,"error":error.to_string()}),
                },
                Err(error) => json!({"error":error.to_string()}),
            };
            self.store.replied(key, response)?;
        }

        Ok(true)
    }
    fn command(&mut self, command: Command) -> Result<Value> {
        match command {
            Command::Start {
                session,
                harness,
                cwd,
                worktree,
                base,
                message,
                text,
                encoded,
                model,
                reasoning,
                access,
                plan,
            } => {
                ensure!(
                    !message.is_empty() && !text.trim().is_empty(),
                    "empty message"
                );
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
                    })?,
                };
                self.command(Command::Send {
                    session,
                    message,
                    text,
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
                let mut checkout = cwd;
                let mut result = json!({"session":session});
                if worktree {
                    let key = uuid::Uuid::new_v4().simple().to_string();
                    let path = self
                        .path
                        .parent()
                        .context("missing data directory")?
                        .join("worktrees")
                        .join(&key);
                    std::fs::create_dir_all(path.parent().context("missing worktree parent")?)?;
                    let branch = format!("rune/{key}");
                    let output = std::process::Command::new("git")
                        .current_dir(&checkout)
                        .args(["worktree", "add", "-b", &branch, "--"])
                        .arg(&path)
                        .arg(base.as_deref().unwrap_or("HEAD"))
                        .output()?;
                    ensure!(
                        output.status.success(),
                        "{}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    checkout = path;
                    result["branch"] = json!(branch);
                }
                self.store
                    .create(&session, &harness, &checkout, parent.as_deref())
                    .with_context(|| format!("could not record chat in {}", checkout.display()))?;
                result["cwd"] = json!(checkout);
                Ok(result)
            }
            Command::Shutdown | Command::Invocations { .. } | Command::Options { .. } => {
                unreachable!()
            }
            Command::Delete { session } => {
                ensure!(
                    session.starts_with("ses_rune_"),
                    "expected a Rune-owned session"
                );
                let ids = self.store.family(&session)?;
                self.store.delete_family(&ids)?;
                for id in ids {
                    if let Some(run) = self.live.remove(&id) {
                        run.cancel.cancel();
                    }
                }
                Ok(Value::Null)
            }
            Command::SetArchived { session, archived } => {
                self.store.session(&session)?;
                ensure!(
                    !archived
                        || self
                            .live
                            .get(&session)
                            .is_none_or(|live| matches!(live.state, Turn::Settled(_))),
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
                encoded,
                model,
                reasoning,
                plan,
                access,
            } => {
                ensure!(
                    !message.is_empty() && !text.trim().is_empty(),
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
                let mut request = driver::request(prompt, cwd, model, resume)?;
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
                self.store.append(
                    &session,
                    &message,
                    &json!({"type":"user","text":text,"options":options}),
                    None,
                )?;
                if let Some(reconfigure) = reuse
                    && let Some(live) = self.live.get_mut(&session)
                {
                    let steer = SteerMessage {
                        prompt: request.prompt.clone(),
                        message_id: Some(message.clone()),
                        attachments: vec![],
                        config: reconfigure.then(|| Box::new(request.clone())),
                    };
                    if live.steering.try_send(steer).is_ok() {
                        live.request = request;
                        live.message = message;
                        step(&mut live.state, Event::Begin)?;
                        return Ok(json!({"accepted":true}));
                    }
                }
                if let Some(prev) = self.live.remove(&session) {
                    prev.cancel.cancel();
                }
                let (sender, steering) = mpsc::channel(8);
                let control = TurnControl::default();
                let cancel = CancellationToken::new();
                self.live.insert(
                    session.clone(),
                    Live {
                        generation: message.clone(),
                        control: control.clone(),
                        request: request.clone(),
                        stop_in_place: harness.stops_turn_in_place(),
                        steering: sender,
                        message: message.clone(),
                        cancel: cancel.clone(),
                        state: Turn::Running,
                    },
                );
                tokio::spawn(
                    Run {
                        control,
                        steering,
                        session,
                        message,
                        harness,
                        request,
                    }
                    .drive(cancel, self.signals.clone()),
                );
                Ok(json!({"accepted":true}))
            }
            Command::Stop { session } => {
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
                if let Effect::Answer(reply, answers) =
                    step(&mut live.state, Event::Answer(request, answers))?
                {
                    reply
                        .send(answers)
                        .map_err(|_| anyhow::anyhow!("agent stopped waiting"))?;
                }
                self.store.append(
                    &session,
                    &live.message,
                    &json!({"type":"inputResolved"}),
                    None,
                )?;
                Ok(Value::Null)
            }
        }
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
        let message = live.message.clone();
        let (body, native) = match update {
            Update::Event(event) => {
                if matches!(event, AgentEvent::Done { .. }) {
                    step(&mut live.state, Event::Done)?;
                }
                driver::project(&event)?
            }

            Update::Input(questions, reply) => {
                let Effect::Request(request) = step(&mut live.state, Event::Ask(reply))? else {
                    return Ok(());
                };
                (
                    json!({"type":"awaitingInput","request":request,"questions":questions}),
                    None,
                )
            }
            Update::Closed(result) => {
                let ended = self.live.remove(&session).context("missing live turn")?;
                if matches!(ended.state, Turn::Settled(_)) {
                    return Ok(());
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
    for live in manager.live.values() {
        live.cancel.cancel();
    }
    while !manager.live.is_empty() {
        let signal = rx.recv().await.context("session channel closed")?;
        manager.signal(signal)?;
    }
    Ok(())
}
