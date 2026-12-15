//! A process owns a bounded slot for its lifetime. Only the launcher label and
//! observed protocol go to disk. A stale record without a live lock is ignored.
use anyhow::{Context, Result, bail};
use rune_mcp_protocol::{Effect, Era, MODERN};
use serde_json::{Value, json};
use std::fs::{File, TryLockError};
use std::io::Read;
use std::path::{Path, PathBuf};

const SLOTS: usize = 64;

#[derive(PartialEq)]
enum State {
    Connecting,
    Discovered,
    Modern,
    Legacy(String),
    MixedDiscovery(String),
    MixedActive(String),
}

impl State {
    fn step(&mut self, effect: &Effect) -> bool {
        use State::*;
        let next = match effect {
            Effect::Negotiated(frame, _) => {
                let v = frame["result"]["protocolVersion"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                match self {
                    Modern | MixedActive(_) => MixedActive(v),
                    Discovered | MixedDiscovery(_) => MixedDiscovery(v),
                    _ => Legacy(v),
                }
            }
            Effect::Discovered(_) => match self {
                Connecting => Discovered,
                Legacy(v) => MixedDiscovery(v.clone()),
                _ => return false,
            },
            Effect::List(req) | Effect::Call(req, _) if req.era == Era::Modern => match self {
                Legacy(v) | MixedDiscovery(v) => MixedActive(v.clone()),
                MixedActive(_) | Modern => return false,
                _ => Modern,
            },
            _ => return false,
        };
        if *self == next {
            return false;
        }
        *self = next;
        true
    }

    fn label(&self) -> String {
        match self {
            Self::Connecting => "Connecting".into(),
            Self::Discovered => "v2 discovered".into(),
            Self::Modern => format!("v2 · {MODERN}"),
            Self::Legacy(v) => format!("Legacy · {v}"),
            Self::MixedDiscovery(v) => format!("Legacy · {v} · v2 discovered"),
            Self::MixedActive(v) => format!("v2 + legacy · {v}"),
        }
    }
}

pub struct Reporter {
    _lease: File,
    path: PathBuf,
    client: String,
    state: State,
}

impl Reporter {
    pub fn open(base: &Path, client: String) -> Result<Self> {
        let dir = base.join("live");
        super::private_dir(&dir)?;
        for i in 0..SLOTS {
            let path = dir.join(format!("{i}.json"));
            let lease = File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path.with_extension("lock"))?;
            match lease.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => continue,
                Err(TryLockError::Error(e)) => return Err(e.into()),
            }
            let this = Self {
                _lease: lease,
                path,
                client,
                state: State::Connecting,
            };
            this.publish()?;
            return Ok(this);
        }
        bail!("all MCP reporting slots are occupied")
    }

    pub fn observe(&mut self, effect: &Effect) {
        if self.state.step(effect) {
            let _ = self.publish();
        }
    }

    fn publish(&self) -> Result<()> {
        let dir = self.path.parent().context("missing MCP directory")?;
        let label = self.state.label();
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut file, &(&self.client, &label))?;
        file.persist(&self.path)?;
        // CLI discovery can open and close a process before Settings paints.
        // Keep only one observation for each of the five known launchers.
        if !matches!(self.state, State::Connecting) {
            let mut last = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer(&mut last, &label)?;
            last.persist(dir.join(format!("{}.last", self.client)))?;
        }
        Ok(())
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub fn read(dir: &Path) -> Result<Value> {
    let mut live = json!({});
    for row in std::fs::read_dir(dir)? {
        let row = row?;
        let path = row.path();
        if !row.file_type()?.is_file() {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().is_some_and(|s| s == "last")
            && matches!(
                stem,
                "codex"
                    | "claude-code"
                    | "external-codex"
                    | "external-claude-code"
                    | "external-other"
            )
        {
            if let Ok(file) = File::open(&path)
                && let Ok(label) = serde_json::from_reader::<_, String>(file.take(256))
            {
                live["last"][stem] = json!(label);
            }
            continue;
        }
        if path.extension().is_none_or(|s| s != "json")
            || stem.parse::<usize>().ok().is_none_or(|i| i >= SLOTS)
        {
            continue;
        }
        let Ok(lease) = File::open(path.with_extension("lock")) else {
            continue;
        };
        if !matches!(lease.try_lock_shared(), Err(TryLockError::WouldBlock)) {
            continue;
        }
        let Ok(data) = File::open(path) else { continue };
        let Ok((name, status)) = serde_json::from_reader::<_, (String, String)>(data.take(512))
        else {
            continue;
        };
        let n = live[&name][&status].as_u64().unwrap_or_default();
        live[&name][&status] = json!(n + 1);
    }
    Ok(live)
}
