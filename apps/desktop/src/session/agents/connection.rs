use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::Arc;

use serde_json::{Value, json};

pub struct Connection {
    pub(super) owner: u64,
    pub(super) commands: Arc<Sender<(Value, Option<super::attachments::Payload>)>>,
    pub events: Receiver<Value>,
    pub(super) findings: Arc<std::sync::Mutex<super::review_findings::Delivery>>,
    events_tx: Sender<Value>,
    wake: Option<rune::Waker>,
    data: PathBuf,
    checkout_revision: Option<u64>,
}

impl Connection {
    pub(super) fn send(&self, mut cmd: Value, payload: Option<super::attachments::Payload>) -> Result<(), String> {
        if cmd["op"] != "start" || cmd["worktree"] != true {
            return self.commands.send((cmd, payload)).map_err(|_| "Agent engine disconnected".into());
        }
        let (commands, events, wake, data) = (Arc::downgrade(&self.commands), self.events_tx.clone(), self.wake.clone(), self.data.clone());
        // A project setup script can take minutes. Keep cancellations and ongoing turns moving.
        std::thread::Builder::new().name("worktree-start".into()).spawn(move || {
            let id = cmd["id"].clone();
            let result = payload.map_or(Ok(()), |p| p.prepare(&mut cmd, &data))
                .and_then(|()| super::worktrees::prepare_start(&mut cmd))
                .and_then(|()| {
                    let _ = events.send(json!({"id":id,"workspaceReady":true}));
                    if let Some(wake) = &wake { wake(); }
                    commands.upgrade().ok_or("Agent engine disconnected")?.send((cmd, None)).map_err(|_| "Agent engine disconnected".into())
                });
            if let Err(error) = result {
                let _ = events.send(json!({"id":id,"error":error}));
                if let Some(wake) = wake { wake(); }
            }
        }).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Synchronize once per change. A new connection starts with an empty subscription set.
    pub(super) fn watch_checkouts(&mut self, revision: u64, directories: &BTreeMap<String, u64>) {
        if self.checkout_revision != Some(revision) {
            let command = json!({"op":"watchCheckouts","directories":directories});
            if self.commands.send((command, None)).is_ok() {
                self.checkout_revision = Some(revision);
            }
        }
    }
}

#[derive(Default)]
pub(super) enum Link {
    #[default]
    Initial,
    RetryAt(f64),
    Online(Connection),
}

pub(super) enum LinkEvent {
    Connected(Connection),
    Retry(f64),
    Idle,
}

pub(super) enum LinkEffect {
    Probe,
    Wait(f64),
    None,
}

impl Link {
    pub(super) fn step(&mut self, event: LinkEvent) {
        *self = match event {
            LinkEvent::Connected(connection) => Self::Online(connection),
            LinkEvent::Retry(at) => Self::RetryAt(at),
            LinkEvent::Idle => Self::Initial,
        };
    }

    pub(super) fn poll(&self, now: f64) -> LinkEffect {
        match self {
            Self::Online(_) => LinkEffect::None,
            Self::RetryAt(at) if *at > now => LinkEffect::Wait(*at),
            Self::RetryAt(_) | Self::Initial => LinkEffect::Probe,
        }
    }
}

pub fn database() -> Option<PathBuf> {
    Some(crate::dirs::data()?.join("agents").join("sessions.sqlite"))
}

pub(super) fn executable() -> Option<PathBuf> {
    let name = format!("zerune-engine{}", std::env::consts::EXE_SUFFIX);
    let packaged = std::env::current_exe().ok()?.with_file_name(&name);
    if packaged.is_file() {
        return Some(packaged);
    }
    #[cfg(debug_assertions)]
    {
        let dev = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../agent-engine/target/debug")
            .join(name);
        if dev.is_file() {
            return Some(dev);
        }
    }
    None
}

/// Cold journal reads run on workers. Drain stdout as the child writes so a large
/// ownership snapshot can fill a pipe without delaying the deadline or exit.
pub(super) fn query(args: &[&std::ffi::OsStr], timeout: std::time::Duration) -> Option<Value> {
    query_while(args, timeout, &|| true)
}

pub(super) fn query_while(
    args: &[&std::ffi::OsStr],
    timeout: std::time::Duration,
    current: &dyn Fn() -> bool,
) -> Option<Value> {
    use std::io::Read;
    let mut command = Command::new(executable()?);
    if !current() { return None; }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x08000000);
    let mut child = command.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let output = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.read_to_end(&mut bytes).ok()?;
        serde_json::from_slice(&bytes).ok()
    });
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success().then(|| output.join().ok().flatten()).flatten(),
            Ok(None) if current() && std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

pub fn start(wake: Option<rune::Waker>, cursor: i64) -> Result<Connection, String> {
    let exe = executable().ok_or("The Rune agent engine is missing from this installation.")?;
    let db = database().ok_or("Rune's data directory is unavailable.")?;
    let mut dir = std::fs::DirBuilder::new();
    dir.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    let data = db.parent().ok_or("Invalid agent data directory")?.to_owned();
    dir.create(&data)
        .map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg("serve").arg(&db).arg(cursor.to_string()).arg("snapshot");
    connect(cmd, data, wake)
}

pub(super) fn watch(wake: Option<rune::Waker>) -> Result<Connection, String> {
    let exe = executable().ok_or("Missing checkout sidecar")?;
    let mut cmd = Command::new(exe);
    cmd.arg("watch-checkouts");
    connect(cmd, PathBuf::new(), wake)
}

/// Read a checkout on a background worker without creating a watch connection.
pub(crate) fn checkout_snapshot_once(directory: &str) -> Option<Value> {
    let mut command = Command::new(executable()?);
    command.arg("checkout-snapshot").arg(directory);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command.output().ok()?;
    if !output.status.success() { return None; }
    serde_json::from_slice::<Option<Value>>(&output.stdout).ok().flatten()
}

pub(super) fn connect(mut cmd: Command, data: PathBuf, wake: Option<rune::Waker>) -> Result<Connection, String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut input = child.stdin.take().ok_or("Agent engine input unavailable")?;
    let output = child
        .stdout
        .take()
        .ok_or("Agent engine output unavailable")?;
    let (commands, rx) = channel::<(Value, Option<super::attachments::Payload>)>();
    let (tx, events) = channel::<Value>();
    let findings = Arc::new(std::sync::Mutex::new(super::review_findings::Delivery::default()));
    let client = Connection { owner: super::turn_review::identity(), findings: findings.clone(), commands: Arc::new(commands), events, events_tx: tx.clone(), wake: wake.clone(), data: data.clone(), checkout_revision: None };
    let errors = tx.clone();
    let writer_wake = wake.clone();
    std::thread::spawn(move || {
        for (mut command, payload) in rx {
            if let Some(payload) = payload
                && let Err(error) = payload.prepare(&mut command, &data)
            {
                let _ = errors.send(json!({"id":command["id"],"error":error}));
                if let Some(wake) = &writer_wake { wake(); }
                continue;
            }
            if writeln!(input, "{command}")
                .and_then(|_| input.flush())
                .is_err()
            {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Ok(value) = serde_json::from_str(&line) {
                if !super::review_findings::receive(&findings, &value) && tx.send(value).is_err() {
                    break;
                }
                if let Some(wake) = &wake {
                    wake();
                }
            }
        }
        let _ = child.wait();
        let _ = tx.send(json!({"disconnected":true}));
        if let Some(wake) = wake {
            wake();
        }
    });
    Ok(client)
}

pub fn shutdown() {
    if let (Some(exe), Some(db)) = (executable(), database())
        && db.is_file()
    {
        let _ = Command::new(exe).arg("shutdown").arg(db).status();
    }
}
