use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::{Value, json};

pub struct Connection {
    pub commands: Sender<Value>,
    pub events: Receiver<Value>,
}

pub fn database() -> Option<PathBuf> {
    Some(crate::dirs::data()?.join("agents").join("sessions.sqlite"))
}

pub(super) fn executable() -> Option<PathBuf> {
    let name = format!("opencode-agent-engine{}", std::env::consts::EXE_SUFFIX);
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
    dir.create(db.parent().ok_or("Invalid agent data directory")?)
        .map_err(|e| e.to_string())?;
    let mut child = Command::new(exe)
        .arg("serve")
        .arg(db)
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
    let (commands, rx) = channel::<Value>();
    let (tx, events) = channel::<Value>();
    std::thread::spawn(move || {
        for command in rx {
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
