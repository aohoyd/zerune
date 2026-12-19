//! Each stdio client owns at most one compressed comparison and one partially
//! decoded file. No patch data crosses the daemon's persistent command queue.
use crate::store::{
    Store,
    turn_review::{Key, payload::Document},
};
use crate::turn_review::capture::Worktree;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use tokio::sync::{mpsc, watch};

const CHUNK: usize = 256 << 10;
const PAGE: usize = 64;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Request {
    ListTurnReviews {
        session: String,
        pin: Option<(i64, i64)>,
        #[serde(default)]
        rediscover: bool,
    },
    OpenTurnReview {
        session: String,
        seq: i64,
        generation: i64,
        handle: u64,
    },
    ReadTurnReview {
        session: String,
        seq: i64,
        generation: i64,
        handle: u64,
        file: usize,
        offset: usize,
        count: usize,
    },
    ReleaseTurnReview,
}

#[derive(Clone)]
struct Guard {
    project: String,
    generation: i64,
    key: Key,
    completed: i64,
}

impl Guard {
    fn valid(&self, db: &Store) -> Result<bool> {
        Ok(
            db.review_preference(&self.project)?.generation == self.generation
                && db.review_visible(&self.key, self.completed)?,
        )
    }
}

struct Pin {
    guard: Guard,
    handle: u64,
    doc: Document,
    partial: Option<(usize, String)>,
}

enum State {
    Closed,
    Open(Box<Pin>),
}

enum Event {
    Open(Box<Pin>),
    Invalidate,
}

fn step(state: &mut State, event: Event) -> Option<u64> {
    match event {
        Event::Open(pin) => *state = State::Open(pin),
        Event::Invalidate => {
            if let State::Open(pin) = std::mem::replace(state, State::Closed) {
                return Some(pin.handle);
            }
        }
    }
    None
}

impl Pin {
    fn read(&mut self, file: usize, offset: usize, count: usize) -> Result<Value> {
        ensure!(
            file < self.doc.files.len() && (1..=PAGE).contains(&count),
            "invalid review range"
        );
        let mut chunks = Vec::new();
        let mut remaining = CHUNK;
        for (index, entry) in self.doc.files.iter().enumerate().skip(file).take(count) {
            let from = if index == file { offset } else { 0 };
            let patch = match self.partial.take() {
                Some((i, patch)) if i == index => Some(patch),
                _ => entry.patch()?,
            };
            let Some(patch) = patch else {
                ensure!(from == 0, "invalid review offset");
                chunks.push(json!({"file":index,"done":true}));
                continue;
            };
            ensure!(
                from < patch.len() && patch.is_char_boundary(from),
                "invalid review offset"
            );
            let to = patch.floor_char_boundary((from + remaining).min(patch.len()));
            let done = to == patch.len();
            chunks.push(json!({"file":index,"offset":from,"text":&patch[from..to],"done":done}));
            if !done {
                self.partial = Some((index, patch));
                break;
            }
            remaining -= to - from;
            if remaining < 4 {
                break;
            }
        }
        Ok(json!({"chunks":chunks}))
    }
}

pub(super) struct Response {
    guard: Option<Guard>,
    body: Value,
}

impl Response {
    pub fn publish(self, db: &Store, out: &mut dyn Write) -> Result<()> {
        if let Some(guard) = self.guard
            && !guard.valid(db).unwrap_or(false)
        {
            writeln!(
                out,
                "{}",
                json!({"id":self.body["id"],"error":"turn review invalidated"})
            )?;
        } else {
            serde_json::to_writer(&mut *out, &self.body)?;
            writeln!(out)?;
        }
        Ok(())
    }
}

struct Reader {
    db: Store,
    state: State,
    scope: Option<(String, String)>,
}

impl Reader {
    async fn request(&mut self, cmd: Value) -> Result<(Value, Option<Guard>)> {
        match serde_json::from_value(cmd)? {
            Request::ListTurnReviews {
                session,
                pin,
                rediscover,
            } => {
                self.db.require_owned(&session)?;
                if rediscover || self.scope.as_ref().is_none_or(|(s, _)| s != &session) {
                    let cwd = PathBuf::from(self.db.session(&session)?.1);
                    let project = match Worktree::discover(cwd).await {
                        Ok(Some(tree)) => Some(tree.project),
                        _ => self.db.saved_review_project(&session)?,
                    };
                    let next = project.map(|project| (session.clone(), project));
                    if self.scope != next {
                        step(&mut self.state, Event::Invalidate);
                        self.scope = next;
                    }
                }
                let Some((_, project)) = &self.scope else {
                    return Ok((Value::Null, None));
                };
                Ok((self.db.turn_summaries(&session, project, pin)?, None))
            }
            Request::OpenTurnReview {
                session,
                seq,
                generation,
                handle,
            } => {
                step(&mut self.state, Event::Invalidate);
                self.db.require_owned(&session)?;
                let (_, project) = self
                    .scope
                    .as_ref()
                    .filter(|(s, _)| s == &session)
                    .context("list this chat first")?;
                let key = Key { session, seq };
                let Some(doc) = self.db.open_review(&key)? else {
                    ensure!(self.db.review_expired(&key, project)?, "unavailable review");
                    return Ok((json!({"status":"expired"}), None));
                };
                ensure!(
                    doc.project == *project && doc.generation == generation,
                    "turn review invalidated"
                );
                let guard = Guard {
                    project: project.clone(),
                    generation,
                    key,
                    completed: doc.completed,
                };
                let result = json!({"status":"open","files":doc.files.iter().map(|f| &f.meta).collect::<Vec<_>>()});
                step(
                    &mut self.state,
                    Event::Open(Box::new(Pin {
                        guard: guard.clone(),
                        doc,
                        handle,
                        partial: None,
                    })),
                );
                Ok((result, Some(guard)))
            }
            Request::ReadTurnReview {
                session,
                seq,
                generation,
                handle,
                file,
                offset,
                count,
            } => {
                let State::Open(pin) = &mut self.state else {
                    anyhow::bail!("closed turn review")
                };
                ensure!(
                    pin.guard.key == Key { session, seq }
                        && pin.guard.generation == generation
                        && pin.handle == handle,
                    "turn review mismatch"
                );
                Ok((pin.read(file, offset, count)?, Some(pin.guard.clone())))
            }
            Request::ReleaseTurnReview => {
                step(&mut self.state, Event::Invalidate);
                Ok((Value::Null, None))
            }
        }
    }

    async fn run(
        mut self,
        mut lists: watch::Receiver<Value>,
        mut documents: watch::Receiver<Value>,
        mut changes: watch::Receiver<i64>,
        output: mpsc::Sender<Response>,
    ) {
        loop {
            let cmd = tokio::select! {
                biased;
                change=changes.changed()=>{
                    if change.is_err() {break;}
                    if !matches!(&self.state,State::Open(pin) if !pin.guard.valid(&self.db).unwrap_or(false)) {
                        continue;
                    }
                    let body = json!({"turnReviewReleased":step(&mut self.state,Event::Invalidate)});
                    if output.send(Response{guard:None,body}).await.is_err() {break;}
                    continue;
                }
                change=lists.changed()=>{
                    if change.is_err() {break;}
                    lists.borrow_and_update().clone()
                }
                change=documents.changed()=>{
                    if change.is_err() {break;}
                    documents.borrow_and_update().clone()
                }
            };
            let id = cmd["id"].clone();
            let response = match self.request(cmd).await {
                Ok((result, guard)) => {
                    let mut body = json!({"id":id});
                    body["result"] = result;
                    Response { guard, body }
                }
                Err(_) => Response {
                    guard: None,
                    body: json!({"id":id,"error":"turn review unavailable"}),
                },
            };
            if output.send(response).await.is_err() {
                break;
            }
        }
    }
}

pub(super) struct Reviews {
    lists: watch::Sender<Value>,
    documents: watch::Sender<Value>,
    changes: watch::Sender<i64>,
    pub replies: mpsc::Receiver<Response>,
}

impl Reviews {
    pub fn start(path: &Path) -> Result<Self> {
        let db = Store::review_reader(path)?;
        // The first publish supplies the persisted switch even without an open chat.
        let (changes, rx) = watch::channel(-1);
        let (lists, list_rx) = watch::channel(Value::Null);
        let (documents, doc_rx) = watch::channel(Value::Null);
        let (output, replies) = mpsc::channel(1);
        let reader = Reader {
            db,
            state: State::Closed,
            scope: None,
        };
        // A separate worker serializes requests, including release on EOF. It
        // never competes with the stdout loop for a runtime worker during decode.
        let runtime = tokio::runtime::Handle::current();
        std::thread::Builder::new()
            .name("turn-reviews".into())
            .spawn(move || runtime.block_on(reader.run(list_rx, doc_rx, rx, output)))?;
        Ok(Self {
            lists,
            documents,
            changes,
            replies,
        })
    }

    pub fn submit(&self, cmd: &mut Value) -> Result<bool> {
        // A client owns one scope and one document. Each read follows its
        // open reply. Keep their latest intents independently during navigation.
        match cmd["op"].as_str() {
            Some("listTurnReviews") => {
                self.lists.send(cmd.take())?;
            }
            Some("openTurnReview") => {
                self.documents.send(cmd.take())?;
            }
            Some("readTurnReview" | "releaseTurnReview") => {
                // A late release must never close a newer handle. A matching
                // release supersedes even an open that the reader hasn't seen.
                let current = {
                    let document = self.documents.borrow();
                    document["handle"] == cmd["handle"] && document["op"] != "releaseTurnReview"
                };
                if current {
                    self.documents.send(cmd.take())?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn publish(&self, db: &Store, out: &mut dyn Write) -> Result<()> {
        let revision = db.turn_review_revision()?;
        if *self.changes.borrow() != revision {
            self.changes.send_replace(revision);
            writeln!(out, "{}", json!({"turnReviewsChanged":revision,"turnCapture":db.turn_capture_enabled()?}))?;
        }
        Ok(())
    }
}
