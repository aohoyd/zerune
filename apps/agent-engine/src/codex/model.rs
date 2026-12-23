//! Zeron reports the requested model in SessionStarted, which is empty when
//! Codex chooses one. Its thread/start and thread/resume replies name the model
//! before the adapter forwards the reply that causes SessionStarted.
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use tempfile::TempDir;
use zerune_proto::{AgentEvent, RunRequest};

pub const ENV: &str = "RUNE_CODEX_THREAD_MODEL";

pub fn prepare(request: &mut RunRequest) -> Option<TempDir> {
    if request.model.is_some() {
        return None;
    }
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir().ok()?;
    request.env.insert(ENV.into(), dir.path().to_str()?.into());
    Some(dir)
}

pub enum Capture {
    Off,
    Awaiting(PathBuf),
}

impl Capture {
    pub fn from_env() -> Self {
        std::env::var_os(ENV).map_or(Self::Off, |dir| Self::Awaiting(dir.into()))
    }

    fn step(&mut self, line: &str) -> Option<(PathBuf, String, String)> {
        let Self::Awaiting(dir) = self else {
            return None;
        };
        if !line.contains("\"model\"") || !line.contains("\"thread\"") {
            return None;
        }
        let frame: Value = serde_json::from_str(line).ok()?;
        let result = &frame["result"];
        let thread = result["thread"]["id"].as_str()?;
        let model = result["model"].as_str()?.trim();
        if thread.is_empty() || model.is_empty() || thread.len() + model.len() > 1024 {
            return None;
        }
        let path = dir.join("model");
        *self = Self::Off;
        Some((path, thread.into(), model.into()))
    }

    pub fn observe(&mut self, line: &str) {
        if let Some((path, thread, model)) = self.step(line)
            && let Ok(file) = std::fs::File::create_new(path)
        {
            // Metadata is optional. A failed write must never stop the provider.
            let _ = serde_json::to_writer(file, &(thread, model));
        }
    }
}

pub fn resolve(dir: TempDir, event: &mut AgentEvent) {
    if let AgentEvent::SessionStarted {
        model, session_id, ..
    } = event
        && model.is_empty()
        && let Ok(file) = std::fs::File::open(dir.path().join("model"))
        && let Ok((thread, name)) = serde_json::from_reader::<_, (String, String)>(file.take(8192))
        && thread == *session_id
    {
        *model = name;
    }
}

// Older journals have only the native thread ID. Look up the current model
// for display without rewriting events or changing future model requests.
pub fn recover<'a>(rows: impl Iterator<Item = &'a mut Value>) {
    let db = std::cell::OnceCell::new();
    for row in rows {
        let event = &row["event"];
        if event["type"] == "sessionStarted"
            && event["harness"] == "codex"
            && event["model"].as_str().is_none_or(str::is_empty)
            && let Some(id) = event["sessionId"].as_str()
            && let Some(db) = db.get_or_init(thread_db)
            && let Ok(model) = db.query_row("SELECT model FROM threads WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            && !model.trim().is_empty()
        {
            row["event"]["threadModel"] = model.into();
        }
    }
}

pub(crate) fn thread_db() -> Option<Connection> {
    let home = std::env::var_os("CODEX_SQLITE_HOME")
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var_os("CODEX_HOME").filter(|s| !s.is_empty()))
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|dir| dir.join(".codex")))?;
    if !home.is_absolute() {
        return None;
    }
    let db = Connection::open_with_flags(
        home.join("state_5.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .ok()?;
    db.busy_timeout(std::time::Duration::ZERO).ok()?;
    Some(db)
}
