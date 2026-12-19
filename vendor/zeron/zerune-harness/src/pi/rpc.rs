use crate::HarnessError;
use serde_json::Value;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::mpsc,
    task::JoinHandle,
};

const MAX_FRAME: usize = 32 * 1024 * 1024;
const MAX_REASSEMBLED: usize = 64 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Client {
    label: &'static str,
    writer: mpsc::UnboundedSender<Value>,
    next_id: Arc<AtomicU64>,
}
impl Client {
    pub fn send(&self, frame: Value) -> Result<(), HarnessError> {
        self.writer
            .send(frame)
            .map_err(|_| HarnessError::Protocol(format!("{} stdin closed", self.label)))
    }
    pub fn request(&self, mut frame: Value) -> Result<String, HarnessError> {
        let id = format!("zeron-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        frame["id"] = Value::String(id.clone());
        self.send(frame)?;
        Ok(id)
    }
}

pub(crate) struct Transport {
    pub client: Client,
    pub incoming: mpsc::Receiver<Result<Value, HarnessError>>,
    reader: JoinHandle<()>,
    writer: JoinHandle<()>,
    #[cfg_attr(not(windows), allow(dead_code))]
    close_input: Arc<tokio::sync::Notify>,
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.reader.abort();
        self.writer.abort();
    }
}
impl Transport {
    pub fn new(
        label: &'static str,
        input: impl AsyncWrite + Unpin + Send + 'static,
        output: impl AsyncRead + Unpin + Send + 'static,
    ) -> Self {
        Self::bounded(label, input, output, MAX_FRAME)
    }

    fn bounded(
        label: &'static str,
        input: impl AsyncWrite + Unpin + Send + 'static,
        output: impl AsyncRead + Unpin + Send + 'static,
        max_frame: usize,
    ) -> Self {
        let (writer_tx, mut writer_rx) = mpsc::unbounded_channel::<Value>();
        let (tx, incoming) = mpsc::channel(256);
        let errors = tx.clone();
        let close_input = Arc::new(tokio::sync::Notify::new());
        let close = close_input.clone();
        let writer = tokio::spawn(async move {
            let mut input = input;
            loop {
                let frame = tokio::select! {
                    biased;
                    frame = writer_rx.recv() => frame,
                    () = close.notified() => None,
                };
                let Some(frame) = frame else { break };
                let mut bytes = serde_json::to_vec(&frame).expect("JSON value");
                bytes.push(b'\n');
                let result = async {
                    input.write_all(&bytes).await?;
                    input.flush().await
                }
                .await;
                if let Err(e) = result {
                    let _ = errors.send(Err(e.into())).await;
                    break;
                }
            }
        });
        let reader = tokio::spawn(async move {
            let mut reader = BufReader::new(output);
            let mut bytes = Vec::new();
            let mut skipping = false;
            let mut chunks = Chunks::default();
            loop {
                let chunk = match reader.fill_buf().await {
                    Ok([]) => {
                        let _ = tx
                            .send(Err(HarnessError::Protocol(format!(
                                "{label} stdout closed"
                            ))))
                            .await;
                        break;
                    }
                    Ok(chunk) => chunk,
                    Err(e) => {
                        let _ = tx.send(Err(e.into())).await;
                        break;
                    }
                };
                let count = chunk
                    .iter()
                    .position(|b| *b == b'\n')
                    .map_or(chunk.len(), |i| i + 1);
                let complete = chunk[count - 1] == b'\n';
                if skipping {
                    reader.consume(count);
                    skipping = !complete;
                    continue;
                }
                if bytes.len() + count > max_frame {
                    tracing::warn!(
                        target: "zerune_harness::pi",
                        "{label} RPC frame over {} MiB dropped",
                        max_frame / (1024 * 1024)
                    );
                    bytes.clear();
                    reader.consume(count);
                    skipping = !complete;
                    continue;
                }
                bytes.extend_from_slice(&chunk[..count]);
                reader.consume(count);
                if !complete {
                    continue;
                }
                if !bytes.iter().all(u8::is_ascii_whitespace) {
                    match parse_frame(&bytes).map(|frame| chunks.accept(frame)) {
                        Some(Ok(None)) => {}
                        Some(Ok(Some(frame))) => {
                            if tx.send(Ok(frame)).await.is_err() {
                                break;
                            }
                        }
                        Some(Err(e)) => {
                            let _ = tx.send(Err(HarnessError::Protocol(e))).await;
                            break;
                        }
                        None => tracing::warn!(
                            target: "zerune_harness::pi",
                            "unparseable {label} RPC line skipped"
                        ),
                    }
                }
                bytes.clear();
            }
        });
        Self {
            client: Client {
                label,
                writer: writer_tx,
                next_id: Arc::new(AtomicU64::new(1)),
            },
            incoming,
            reader,
            writer,
            close_input,
        }
    }

    pub fn close_input_for_teardown(&self) {
        #[cfg(windows)]
        self.close_input.notify_one();
    }
}

fn parse_frame(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice(bytes).ok().or_else(|| {
        let repaired = replace_lone_surrogates(bytes)?;
        serde_json::from_slice(&repaired).ok()
    })
}

fn replace_lone_surrogates(bytes: &[u8]) -> Option<Vec<u8>> {
    fn unit(bytes: &[u8], at: usize) -> Option<u16> {
        if bytes.get(at..at + 2)? != b"\\u" {
            return None;
        }
        let hex = bytes.get(at + 2..at + 6)?;
        if !hex.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        u16::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut changed = false;
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            out.push(bytes[at]);
            at += 1;
            continue;
        }
        match unit(bytes, at) {
            Some(0xD800..=0xDBFF) if matches!(unit(bytes, at + 6), Some(0xDC00..=0xDFFF)) => {
                out.extend_from_slice(&bytes[at..at + 12]);
                at += 12;
            }
            Some(0xD800..=0xDFFF) => {
                out.extend_from_slice(b"\\ufffd");
                changed = true;
                at += 6;
            }
            Some(_) => {
                out.extend_from_slice(&bytes[at..at + 6]);
                at += 6;
            }
            None => {
                let end = (at + 2).min(bytes.len());
                out.extend_from_slice(&bytes[at..end]);
                at = end;
            }
        }
    }
    changed.then_some(out)
}

#[derive(Default)]
struct Chunks {
    id: String,
    count: u64,
    length: usize,
    data: Vec<u8>,
    next: u64,
}
impl Chunks {
    fn accept(&mut self, frame: Value) -> Result<Option<Value>, String> {
        use base64::Engine;
        if frame["type"] != "rpc_chunk" {
            if self.next > 0 {
                return Err("RPC chunk sequence interrupted".into());
            }
            return Ok(Some(frame));
        }
        let id = frame["chunkId"].as_str().unwrap_or_default();
        let (Some(index), Some(count), Some(length)) = (
            frame["index"].as_u64(),
            frame["count"].as_u64(),
            frame["byteLength"].as_u64(),
        ) else {
            return Err("malformed RPC chunk".into());
        };
        let length = usize::try_from(length).unwrap_or(usize::MAX);
        if index == 0 {
            if self.next > 0 {
                return Err("RPC chunk sequence interrupted".into());
            }
            if id.is_empty() || count == 0 || length > MAX_REASSEMBLED {
                return Err("RPC chunk sequence exceeds the reassembly limit".into());
            }
            *self = Self {
                id: id.into(),
                count,
                length,
                data: Vec::new(),
                next: 0,
            };
        } else if index != self.next
            || id != self.id
            || count != self.count
            || length != self.length
        {
            return Err("RPC chunk sequence out of order".into());
        }
        let part = base64::engine::general_purpose::STANDARD
            .decode(frame["data"].as_str().unwrap_or_default())
            .map_err(|e| format!("invalid RPC chunk data: {e}"))?;
        if part.is_empty() && self.count > 1 {
            return Err("empty RPC chunk in a multi-chunk sequence".into());
        }
        if self.data.len() + part.len() > self.length {
            return Err("RPC chunk data exceeds its byteLength".into());
        }
        self.data.extend_from_slice(&part);
        self.next += 1;
        if self.next < self.count {
            return Ok(None);
        }
        let data = std::mem::take(&mut self.data);
        *self = Self::default();
        if data.len() != length {
            return Err("RPC chunk data does not match its byteLength".into());
        }
        parse_frame(&data)
            .map(Some)
            .ok_or_else(|| "invalid chunked RPC JSON".into())
    }
}
