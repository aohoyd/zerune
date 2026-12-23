//! Read a single owned Codex rollout on demand. No additional copy of the conversation
//! is persisted. The desktop receives sizes and labels, then one preview per selection.
#[path = "context/items.rs"]
mod items;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};

use items::History;

pub fn run() -> Result<()> {
    let path = std::env::args_os().nth(2).context("missing journal")?;
    let session = std::env::args().nth(3).context("missing session")?;
    let part = std::env::args().nth(4).unwrap_or_default();
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    let thread: Option<String> = db.query_row(
        "SELECT native FROM live_sessions WHERE id=?1 AND harness='codex'
         AND (SELECT json_extract(body,'$.boundary') FROM events WHERE session=?1
              AND json_extract(body,'$.type')='rewind' ORDER BY seq DESC LIMIT 1) IS NULL",
        [session],
        |row| row.get(0),
    )?;
    let Some(thread) = thread else { return Ok(()) };
    let codex = crate::codex_model::thread_db().context("missing Codex index")?;
    let path: String = codex.query_row(
        "SELECT rollout_path FROM threads WHERE id=?1",
        [&thread],
        |r| r.get(0),
    )?;
    let file = rollout(Path::new(&path))?;
    let data = read(file, &thread)?;
    let reply = if part.is_empty() {
        data.summary()
    } else {
        data.history.preview(&part)
    };
    serde_json::to_writer(std::io::stdout().lock(), &reply)?;
    Ok(())
}

fn rollout(path: &Path) -> Result<std::fs::File> {
    let root = std::env::var_os("CODEX_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".codex")))
        .context("missing Codex home")?;
    let relative = path.strip_prefix(&root)?;
    ensure!(
        root.is_absolute()
            && (relative.starts_with("sessions") || relative.starts_with("archived_sessions"))
    );
    ensure!(path.extension().is_some_and(|ext| ext == "jsonl"));
    let mut parts = relative.components().peekable();
    #[cfg(unix)]
    let mut file = {
        use rustix::fs::{Mode, OFlags, open};
        open(
            &root,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
    };
    #[cfg(windows)]
    let mut dir = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
    while let Some(component) = parts.next() {
        let Component::Normal(name) = component else {
            anyhow::bail!("invalid rollout path")
        };
        let last = parts.peek().is_none();
        #[cfg(unix)]
        {
            use rustix::fs::{Mode, OFlags, openat};
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            file = openat(
                &file,
                name,
                flags
                    | if last {
                        OFlags::NONBLOCK
                    } else {
                        OFlags::DIRECTORY
                    },
                Mode::empty(),
            )?;
            if last {
                let fin = std::fs::File::from(file);
                ensure!(fin.metadata()?.is_file());
                return Ok(fin);
            }
        }
        #[cfg(windows)]
        {
            use cap_std::fs::OpenOptionsExt;
            use std::os::windows::fs::MetadataExt;
            ensure!(!name.to_string_lossy().contains(':'));
            let mut opts = cap_std::fs::OpenOptions::new();
            opts.read(true)
                .custom_flags(0x00200000 | if last { 0 } else { 0x02000000 });
            let file = dir.open_with(name, &opts)?.into_std();
            let meta = file.metadata()?;
            ensure!(meta.file_attributes() & 0x400 == 0);
            if last {
                ensure!(meta.is_file());
                return Ok(file);
            }
            ensure!(meta.is_dir());
            dir = cap_std::fs::Dir::from_std_file(file);
        }
    }
    anyhow::bail!("missing rollout")
}

#[derive(Default)]
struct Window {
    history: History,
    requests: Requests,
    limit: Option<u64>,
    compacted: bool,
}

#[derive(Default)]
struct Requests {
    report: Report,
    steps: Vec<Value>,
    end: usize,
}

// Codex may emit token_count after the next tool output. Match the usage
// without shifting the response boundary captured by token_usage_record.
#[derive(Default)]
enum Report {
    #[default]
    Initial,
    Recorded {
        usage: [u64; 6],
        cumulative: Option<u64>,
    },
    Counted(u64),
}

enum Event<'a> {
    Count(&'a Value),
    Record(&'a Value),
    Compact,
}

fn tokens(usage: &Value) -> [u64; 6] {
    [
        "input_tokens",
        "cached_input_tokens",
        "cache_write_input_tokens",
        "output_tokens",
        "reasoning_output_tokens",
        "total_tokens",
    ]
    .map(|key| usage[key].as_u64().unwrap_or_default())
}

impl Requests {
    fn step(&mut self, event: Event<'_>, history: &History) -> Result<()> {
        let cumulative = match self.report {
            Report::Initial => None,
            Report::Recorded { cumulative, .. } => cumulative,
            Report::Counted(n) => Some(n),
        };
        let [input, read, write, output, reasoning, total] = match event {
            Event::Compact => {
                // A repeated cumulative count still belongs to the previous window.
                self.steps.clear();
                self.end = 0;
                return Ok(());
            }
            Event::Record(record) => {
                let usage = tokens(record);
                self.report = Report::Recorded { usage, cumulative };
                usage
            }
            Event::Count(info) => {
                let Some(n) = info["total_token_usage"]["total_tokens"].as_u64() else {
                    return Ok(());
                };
                if cumulative == Some(n) || !info["last_token_usage"].is_object() {
                    return Ok(());
                }
                let last = tokens(&info["last_token_usage"]);
                let paired = matches!(self.report, Report::Recorded { usage, .. } if usage == last);
                self.report = Report::Counted(n);
                if paired {
                    return Ok(());
                }
                last
            }
        };
        ensure!(self.steps.len() < 2048);
        let primary = history.parts[self.end..]
            .iter()
            .max_by_key(|p| p.text.len());
        self.end = history.parts.len();
        self.steps.push(json!({
            "input": input, "read": read, "write": write, "output": output,
            "reasoning": reasoning, "total": total,
            "primary": primary.map(|p| p.category), "label": primary.map(|p| &p.title),
        }));
        Ok(())
    }
}

impl Window {
    fn summary(&self) -> Value {
        let tokenizer = tiktoken::encoding::o200k_base();
        let parts: Vec<_> = self
            .history
            .parts
            .iter()
            .map(|p| p.summary(&tokenizer))
            .collect();
        json!({"parts":parts, "requests":self.requests.steps, "limit":self.limit, "compacted":self.compacted})
    }
}

fn read(file: std::fs::File, thread: &str) -> Result<Window> {
    // Snapshot the length so a streaming writer cannot extend the read indefinitely.
    let len = file.metadata()?.len();
    ensure!(len <= 128 * 1024 * 1024);
    let mut reader = BufReader::new(file.take(len));
    let mut buf = Vec::new();
    let mut window = Window::default();
    for index in 0.. {
        buf.clear();
        let n = reader
            .by_ref()
            .take(16 * 1024 * 1024)
            .read_until(b'\n', &mut buf)?;
        ensure!(n < 16 * 1024 * 1024);
        if buf.last() != Some(&b'\n') {
            break;
        }
        let row: Value = serde_json::from_slice(&buf)?;
        let p = &row["payload"];
        let kind = row["type"].as_str().unwrap_or_default();
        if index == 0 {
            ensure!(kind == "session_meta" && p["id"] == thread);
        }
        match kind {
            "session_meta" => {
                ensure!(p["id"] == thread);
                window.history.base(p)?;
            }
            "response_item" => window.history.item(p)?,
            "token_usage_record" if p["usage"].is_object() => {
                window
                    .requests
                    .step(Event::Record(&p["usage"]), &window.history)?;
            }
            "event_msg" if p["type"] == "token_count" && p["info"].is_object() => {
                let info = &p["info"];
                window.limit = info["model_context_window"].as_u64().or(window.limit);
                window.requests.step(Event::Count(info), &window.history)?;
            }
            "compacted" => {
                window.history.compact(p)?;
                window.requests.step(Event::Compact, &window.history)?;
                window.compacted = true;
            }
            // Never attribute discarded material to a reverted thread.
            "event_msg" if p["type"] == "thread_rolled_back" => anyhow::bail!("history reverted"),
            _ => {}
        }
    }
    if !window.requests.steps.is_empty() {
        window.history.parts.truncate(window.requests.end);
    }
    Ok(window)
}
