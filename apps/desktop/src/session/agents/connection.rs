use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::{Value, json};

pub struct Connection {
    pub(super) commands: Sender<(Value, Option<super::attachments::Payload>)>,
    pub events: Receiver<Value>,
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
    let mut child = Command::new(exe)
        .arg("serve")
        .arg(&db)
        .arg(cursor.to_string())
        .arg("snapshot")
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
                if tx.send(value).is_err() {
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
    Ok(Connection { commands, events })
}

pub fn shutdown() {
    if let (Some(exe), Some(db)) = (executable(), database())
        && db.is_file()
    {
        let _ = Command::new(exe).arg("shutdown").arg(db).status();
    }
}
