use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot};

use crate::HarnessError;
use crate::process::{ChildStdin, ChildStdout};

#[derive(Debug)]
pub(crate) enum Incoming {
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// Delivered in FIFO order on the incoming notification channel at the exact
    /// stdout position where a tracked RPC response arrived, carrying its outcome
    /// so superseded prompts can be finalized in wire order.
    ResponseBarrier {
        id: i64,
        outcome: Result<Value, String>,
    },
    Eof,
}

type StdoutObserver = Box<dyn Fn(&str) + Send>;

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, String>>>>>;

const EXITED: &str = "app-server exited before responding";
const STDIN_CLOSED: &str = "app-server stdin closed";

pub(crate) fn transport_lost(error: &HarnessError) -> bool {
    let HarnessError::Protocol(message) = error else {
        return false;
    };
    message
        .split_once(": ")
        .is_some_and(|(_, reason)| reason.starts_with(EXITED) || reason.starts_with(STDIN_CLOSED))
}

struct VoiceRouter {
    sender: mpsc::Sender<Incoming>,
    overflow: Arc<AtomicBool>,
    abort_media: Box<dyn Fn() + Send + Sync>,
}

#[derive(Clone)]
pub(crate) struct RpcClient {
    next_id: Arc<AtomicI64>,
    pending: Pending,
    barriers: Arc<Mutex<HashSet<i64>>>,
    writer: mpsc::UnboundedSender<String>,
    closed: Arc<AtomicBool>,
    voice_router: Arc<Mutex<Option<VoiceRouter>>>,
    #[cfg_attr(not(windows), allow(dead_code))]
    close_stdin: Arc<tokio::sync::Notify>,
}

impl RpcClient {
    pub fn new(stdin: ChildStdin, stdout: ChildStdout) -> (Self, mpsc::Receiver<Incoming>) {
        Self::with_stdout_observer(stdin, stdout, None)
    }

    pub(crate) fn with_stdout_observer(
        stdin: ChildStdin,
        stdout: ChildStdout,
        observer: Option<StdoutObserver>,
    ) -> (Self, mpsc::Receiver<Incoming>) {
        let (writer_tx, writer_rx) = mpsc::unbounded_channel::<String>();
        let pending: Pending = Arc::default();
        let barriers: Arc<Mutex<HashSet<i64>>> = Arc::default();
        let (incoming_tx, incoming_rx) = mpsc::channel(256);
        let closed = Arc::new(AtomicBool::new(false));
        let close_stdin = Arc::new(tokio::sync::Notify::new());
        tokio::spawn(write_loop(
            stdin,
            writer_rx,
            Arc::clone(&pending),
            closed.clone(),
            close_stdin.clone(),
        ));
        let voice_router = Arc::default();
        tokio::spawn(read_loop(
            stdout,
            Arc::clone(&pending),
            Arc::clone(&barriers),
            incoming_tx,
            closed.clone(),
            observer,
            Arc::clone(&voice_router),
        ));
        (
            Self {
                next_id: Arc::new(AtomicI64::new(0)),
                pending,
                barriers,
                writer: writer_tx,
                closed,
                voice_router,
                close_stdin,
            },
            incoming_rx,
        )
    }

    pub fn subscribe_voice(
        &self,
        abort_media: impl Fn() + Send + Sync + 'static,
    ) -> (mpsc::Receiver<Incoming>, Arc<AtomicBool>) {
        let (tx, rx) = mpsc::channel(32);
        let overflow = Arc::new(AtomicBool::new(false));
        *self.voice_router.lock().expect("voice router") = Some(VoiceRouter {
            sender: tx,
            overflow: overflow.clone(),
            abort_media: Box::new(abort_media),
        });
        (rx, overflow)
    }

    pub fn unsubscribe_voice(&self, overflow: &Arc<AtomicBool>) {
        let mut router = self.voice_router.lock().expect("voice router");
        if router
            .as_ref()
            .is_some_and(|r| Arc::ptr_eq(&r.overflow, overflow))
        {
            *router = None;
        }
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn close_stdin_for_teardown(&self) {
        #[cfg(windows)]
        self.close_stdin();
    }

    #[cfg(windows)]
    fn close_stdin(&self) {
        self.close_stdin.notify_one();
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, HarnessError> {
        self.request_now(method, params).await
    }

    pub fn request_now(
        &self,
        method: &str,
        params: Value,
    ) -> futures::future::BoxFuture<'static, Result<Value, HarnessError>> {
        self.request_now_inner(method, params, false).1
    }

    pub fn request_now_with_barrier(
        &self,
        method: &str,
        params: Value,
    ) -> (i64, futures::future::BoxFuture<'static, Result<Value, HarnessError>>) {
        self.request_now_inner(method, params, true)
    }

    fn request_now_inner(
        &self,
        method: &str,
        params: Value,
        with_barrier: bool,
    ) -> (i64, futures::future::BoxFuture<'static, Result<Value, HarnessError>>) {
        let method = method.to_owned();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().expect("pending lock");
            if self.is_closed() {
                return (
                    id,
                    Box::pin(async move {
                        Err(HarnessError::Protocol(format!("{method}: {EXITED}")))
                    }),
                );
            }
            if with_barrier {
                self.barriers.lock().expect("barriers lock").insert(id);
            }
            pending.insert(id, tx);
        }
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        if self.writer.send(line.to_string()).is_err() {
            self.pending.lock().expect("pending lock").remove(&id);
            if with_barrier {
                self.barriers.lock().expect("barriers lock").remove(&id);
            }
            return (
                id,
                Box::pin(async move {
                    Err(HarnessError::Protocol(format!("{method}: {STDIN_CLOSED}")))
                }),
            );
        }
        (
            id,
            Box::pin(async move {
                match rx.await {
                    Ok(Ok(result)) => Ok(result),
                    Ok(Err(message)) => Err(HarnessError::Protocol(format!("{method}: {message}"))),
                    Err(_) => Err(HarnessError::Protocol(format!("{method}: {EXITED}"))),
                }
            }),
        )
    }

    pub fn notify(&self, method: &str, params: Option<Value>) {
        let line = match params {
            Some(params) => json!({ "jsonrpc": "2.0", "method": method, "params": params }),
            None => json!({ "jsonrpc": "2.0", "method": method }),
        };
        let _ = self.writer.send(line.to_string());
    }

    pub fn respond(&self, id: &Value, result: Value) {
        let line = json!({ "jsonrpc": "2.0", "id": id, "result": result });
        let _ = self.writer.send(line.to_string());
    }

    pub fn respond_error(&self, id: &Value, code: i64, message: &str) {
        let line = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        });
        let _ = self.writer.send(line.to_string());
    }
}

async fn write_loop(
    mut stdin: ChildStdin,
    mut rx: mpsc::UnboundedReceiver<String>,
    pending: Pending,
    closed: Arc<AtomicBool>,
    close: Arc<tokio::sync::Notify>,
) {
    loop {
        let line = tokio::select! {
            biased;
            line = rx.recv() => line,
            () = close.notified() => None,
        };
        let Some(line) = line else { return };
        let write = async {
            stdin.write_all(line.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            stdin.flush().await
        };
        if let Err(e) = write.await {
            tracing::debug!(target: "zerune_harness::rpc", "stdin write failed (tolerated): {e}");
            fail_pending(&pending, &closed, &format!("{STDIN_CLOSED} ({e})"));
            return;
        }
    }
}

fn fail_pending(pending: &Pending, closed: &AtomicBool, reason: &str) {
    let mut pending = pending.lock().expect("pending lock");
    closed.store(true, Ordering::Release);
    for (_, sender) in pending.drain() {
        let _ = sender.send(Err(reason.to_owned()));
    }
}

fn response_id(id: &Value) -> Option<i64> {
    if let Some(n) = id.as_i64() {
        return Some(n);
    }
    if let Some(s) = id.as_str() {
        return s.parse().ok();
    }
    id.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64)
}

fn response_error(error: &Value) -> String {
    let Some(message) = error.get("message").and_then(Value::as_str) else {
        return error.to_string();
    };
    let mut rendered = message.to_owned();
    if let Some(code) = error.get("code").and_then(Value::as_i64) {
        rendered.push_str(&format!(" (code {code})"));
    }
    if let Some(data) = error.get("data").filter(|v| !v.is_null()) {
        let detail = data
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| data.to_string());
        if !detail.is_empty() {
            rendered.push_str(": ");
            rendered.push_str(&detail);
        }
    }
    rendered
}

async fn read_loop(
    stdout: ChildStdout,
    pending: Pending,
    barriers: Arc<Mutex<HashSet<i64>>>,
    tx: mpsc::Sender<Incoming>,
    closed: Arc<AtomicBool>,
    observer: Option<StdoutObserver>,
    voice_router: Arc<Mutex<Option<VoiceRouter>>>,
) {
    let mut lines = crate::lossy_lines::lossy_lines(stdout);
    while let Ok(Some(line)) = lines.next_line().await {
        let line = line.trim();
        if let Some(url) =
            line.strip_prefix("Open the following link to authenticate the ACP server: ")
        {
            if let Some(observer) = &observer {
                observer(url);
            }
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let Ok(mut msg) = serde_json::from_str::<Value>(line) else {
            tracing::debug!(target: "zerune_harness::rpc", "non-JSON stdout line (skipped)");
            continue;
        };
        if !msg.is_object() || msg.get("jsonrpc").is_some_and(|version| version != "2.0") {
            continue;
        }
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id");
        match (method, id) {
            (None, Some(id)) => {
                let bare = msg
                    .as_object()
                    .is_some_and(|frame| frame.keys().all(|k| k == "jsonrpc" || k == "id"));
                if msg.get("result").is_none() && msg.get("error").is_none() && !bare {
                    continue;
                }
                let Some(id) = response_id(id) else { continue };
                let Some(sender) = pending.lock().expect("pending lock").remove(&id) else {
                    continue;
                };
                let emit_barrier = barriers.lock().expect("barriers lock").remove(&id);
                let outcome = match msg.get("error") {
                    Some(err) => Err(response_error(err)),
                    None => Ok(msg
                        .get_mut("result")
                        .map(Value::take)
                        .unwrap_or(Value::Null)),
                };
                if emit_barrier {
                    let _ = tx
                        .send(Incoming::ResponseBarrier {
                            id,
                            outcome: outcome.clone(),
                        })
                        .await;
                }
                let _ = sender.send(outcome);
            }
            (Some(method), Some(id)) => {
                let incoming = Incoming::Request {
                    id: id.clone(),
                    method: method.to_owned(),
                    params: msg
                        .get_mut("params")
                        .map(Value::take)
                        .unwrap_or(Value::Null),
                };
                if tx.send(incoming).await.is_err() {
                    return;
                }
            }
            (Some(method), None) => {
                let realtime = method.starts_with("thread/realtime/");
                let account_updated = method == "account/updated";
                let incoming = Incoming::Notification {
                    method: method.to_owned(),
                    params: msg
                        .get_mut("params")
                        .map(Value::take)
                        .unwrap_or(Value::Null),
                };
                if let Some(router) = voice_router.lock().expect("voice router").as_ref() {
                    if account_updated {
                        (router.abort_media)();
                        if let Incoming::Notification { method, params } = &incoming {
                            let copy = Incoming::Notification {
                                method: method.clone(),
                                params: params.clone(),
                            };
                            if router.sender.try_send(copy).is_err() {
                                router.overflow.store(true, Ordering::Release);
                            }
                        }
                    } else if realtime {
                        if router.sender.try_send(incoming).is_err() {
                            router.overflow.store(true, Ordering::Release);
                            (router.abort_media)();
                        }
                        continue;
                    }
                }
                if tx.send(incoming).await.is_err() {
                    return;
                }
            }
            (None, None) => {}
        }
    }
    closed.store(true, Ordering::Release);
    pending.lock().expect("pending lock").clear();
    if let Some(router) = voice_router.lock().expect("voice router").as_ref() {
        (router.abort_media)();
    }
    let _ = tx.send(Incoming::Eof).await;
}
