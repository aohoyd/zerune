//! Preserve the provider's plan item and permission gate across zerune-harness's
//! general-purpose text and question interfaces, including a CLI entering plan mode mid-run.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use zerune_harness::process::{Command, Stdio};
use zerune_harness::{ClaudeHarness, CodexHarness, Harness};
use zerune_proto::{AccessMode, RunRequest};

pub const GATE: &str = "RUNE_PLAN_GATE";
const BINARY: &str = "RUNE_PLAN_PROVIDER_BINARY";
const AFTER: &str = "RUNE_PLAN_AFTER_MODE";
// UserInputQuestion drops the Codex RPC method and isSecret. Preserve both in
// the normalized header until the sidecar builds the form and its journal entry.
const CUSTOM_ANSWER: &str = "\u{1e}rune-custom-answer\u{1f}";
const SECRET_ANSWER: &str = "\u{1e}rune-secret-answer\u{1f}";

pub fn timeline_question(q: &zerune_proto::UserInputQuestion) -> bool {
    q.header.ends_with(CUSTOM_ANSWER)
}

pub fn question_json(q: &zerune_proto::UserInputQuestion, claude_question: bool) -> Value {
    let mut field = json!(q);
    let header = q.header.strip_suffix(CUSTOM_ANSWER)
        .or_else(|| q.header.strip_suffix(SECRET_ANSWER));
    if let Some(header) = header {
        field["header"] = header.into();
    }
    field["allowCustom"] = (q.options.is_empty() || header.is_some() || claude_question).into();
    field
}

const NATIVE_PLAN: &str = "\u{1e}rune-codex-plan\u{1f}";

pub fn adapt(
    id: &str,
    harness: Box<dyn Harness>,
    req: &mut RunRequest,
) -> Result<Box<dyn Harness>> {
    req.env.insert("RUNE_PLAN_REVIEW".into(), "1".into());
    if !matches!(id, "codex" | "claude-code") {
        return Ok(harness);
    }
    let binary = harness
        .executable_path()
        .context("agent executable unavailable")?;
    // A fixed executable bypasses the upstream Codex launcher's version probe. Check
    // the real executable using the same minimum and prerelease behavior.
    if id == "codex"
        && let Some(version) = harness
            .model_context()
            .ok()
            .flatten()
            .and_then(|ctx| ctx.binary_version)
            .and_then(|v| semver::Version::parse(&v).ok())
    {
        ensure!(
            (version.major, version.minor, version.patch) >= (0, 146, 0),
            "Codex CLI {version} is too old. Update it to 0.146.0 or newer."
        );
    }
    if id == "claude-code" {
        req.env
            .insert(GATE.into(), uuid::Uuid::new_v4().to_string());
    }
    req.env.insert(
        BINARY.into(),
        binary
            .to_str()
            .context("agent path must be Unicode")?
            .into(),
    );
    let after = match req.access {
        _ if req.auto_approve => "bypassPermissions",
        AccessMode::AutoAcceptEdits => "acceptEdits",
        AccessMode::Auto => "auto",
        _ => "default",
    };
    req.env.insert(AFTER.into(), after.into());
    let adapter = std::env::current_exe()?;
    Ok(if id == "codex" {
        Box::new(CodexHarness::new().with_executable(adapter))
    } else {
        Box::new(ClaudeHarness::new().with_executable(adapter))
    })
}

// ExitPlanMode can supply the Markdown inline or the plan file in Claude's config directory.
// As in Zeron's crates/harness/src/claude/ext/plan.rs, scope fallback reads to that directory.
fn markdown(input: &Value) -> Option<String> {
    if let Some(text) = input["plan"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(text.into());
    }
    let root = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|home| PathBuf::from(home).join(".claude"))
        })?;
    let path = Path::new(input["planFilePath"].as_str()?);
    if !path.is_absolute() || path.parent()? != root.join("plans") || path.extension()? != "md" {
        return None;
    }
    let file = open_plan(&root, path.file_name()?).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return None;
    }
    let mut text = String::new();
    file.take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= 4 * 1024 * 1024 && !text.trim().is_empty()).then_some(text)
}

// A plan path can be replaced while Claude waits for a decision. Pin each directory
// and open the final regular file without following links.
#[cfg(unix)]
fn open_plan(root: &Path, name: &std::ffi::OsStr) -> std::io::Result<std::fs::File> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let read = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let config = open(root, read | OFlags::DIRECTORY, Mode::empty())?;
    let plans = openat(config, "plans", read | OFlags::DIRECTORY, Mode::empty())?;
    Ok(openat(plans, name, read | OFlags::NONBLOCK, Mode::empty())?.into())
}

#[cfg(windows)]
fn open_plan(root: &Path, name: &std::ffi::OsStr) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let open = |path: &Path, directory: bool| {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .custom_flags(0x00200000 | if directory { 0x02000000 } else { 0 })
            .open(path)?;
        let meta = file.metadata()?;
        if meta.file_attributes() & 0x400 != 0 || meta.is_dir() != directory {
            return Err(std::io::Error::other("invalid plan path"));
        }
        Ok(file)
    };
    if name.to_string_lossy().contains(':') {
        return Err(std::io::Error::other("invalid plan filename"));
    }
    let _root = open(root, true)?;
    let dir = root.canonicalize()?.join("plans");
    let _plans = open(&dir, true)?;
    open(&dir.join(name), false)
}

#[derive(Default)]
struct Gates(HashMap<String, Value>);

impl Gates {
    fn review_request(&mut self, frame: &mut Value, gate: Option<&str>) -> bool {
        if frame["method"] == "item/tool/requestUserInput"
            && let Some(questions) = frame["params"]["questions"].as_array_mut()
        {
            for q in questions.iter_mut().filter(|q| q.is_object()) {
                let header = ["header", "title", "label"].iter().find_map(|key| q[*key].as_str())
                    .filter(|s| !s.is_empty()).unwrap_or("Codex question");
                let marker = if q["isSecret"] == true || q["is_secret"] == true {
                    SECRET_ANSWER
                } else {
                    CUSTOM_ANSWER
                };
                q["header"] = format!("{header}{marker}").into();
            }
            return true;
        }
        if frame["method"] == "item/completed"
            && frame["params"]["item"]["type"] == "plan"
            && let Some(text) = frame["params"]["item"]["text"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
        {
            frame["params"]["item"]["text"] = format!("{NATIVE_PLAN}{text}").into();
            return true;
        }
        if frame["type"] != "control_request"
            || frame["request"]["subtype"] != "can_use_tool"
            || frame["request"]["tool_name"] != "ExitPlanMode"
            || !frame["parent_tool_use_id"].is_null()
        {
            return false;
        }
        let Some(id) = frame["request_id"].as_str() else {
            return false;
        };
        let Some(gate) = gate else { return false };
        let Some(plan) = markdown(&frame["request"]["input"]) else {
            return false;
        };
        self.0.insert(id.into(), frame["request"]["input"].take());
        frame["request"]["tool_name"] = "AskUserQuestion".into();
        frame["request"]["input"] = json!({"questions":[{"header":gate,"question":plan,
            "multiSelect":true,"options":[{"label":"Approve"},{"label":"Request changes"}]}]});
        true
    }

    fn review_response(&mut self, frame: &mut Value, mode: &str) -> bool {
        if frame["type"] != "control_response" {
            return false;
        }
        let Some(input) = frame["response"]["request_id"]
            .as_str()
            .and_then(|id| self.0.remove(id))
        else {
            return false;
        };
        let response = &mut frame["response"]["response"];
        let labels = response["updatedInput"]["answers"]
            .as_object()
            .and_then(|answers| answers.values().next())
            .and_then(Value::as_array);
        *response = match labels.map(Vec::as_slice) {
            Some([label]) if label == "Approve" => json!({"behavior":"allow","updatedInput":input,
                "updatedPermissions":[{"type":"setMode","mode":mode,"destination":"session"}]}),
            Some([label, feedback]) if label == "Request changes" && feedback.is_string() => {
                json!({"behavior":"deny","message":feedback})
            }
            _ => json!({"behavior":"deny","message":"Plan review cancelled."}),
        };
        true
    }
}

pub async fn run() -> Result<()> {
    let mut images = crate::codex_images::Source::from_env()?;
    let mut questions = crate::codex_questions::Wire::from_env();
    let mut model = crate::codex_model::Capture::from_env();
    let binary = std::env::var_os(BINARY).context("missing plan provider executable")?;
    let mode = std::env::var_os(AFTER)
        .and_then(|v| v.into_string().ok())
        .context("missing plan permission mode")?;
    let gate = std::env::var_os(GATE).and_then(|v| v.into_string().ok());
    let mut cmd = Command::new(&binary);
    zerune_harness::compose_child_path(&mut cmd, Path::new(&binary));
    cmd.args(std::env::args_os().skip(1));
    crate::integrations::provider(&mut cmd);
    let mut child = cmd
        .env_remove(BINARY)
        .env_remove(AFTER)
        .env_remove(GATE)
        .env_remove(crate::codex_questions::ENV)
        .env_remove(crate::codex_model::ENV)
        .env_remove(crate::codex_history::ENV)
        .env_remove(crate::codex_images::DATABASE)
        .env_remove(crate::codex_images::SESSION)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut to_provider = child.stdin.take();
    let mut from_provider =
        BufReader::new(child.stdout.take().context("agent output unavailable")?).lines();
    // A Tokio stdin read cannot be cancelled. A dedicated thread lets the adapter
    // exit immediately when the provider closes stdout while its host still owns stdin.
    let (host_lines, mut from_host) = tokio::sync::mpsc::channel(8);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if host_lines.blocking_send(line).is_err() {
                break;
            }
        }
    });
    let mut to_host = tokio::io::stdout();
    let mut gates = Gates::default();
    loop {
        tokio::select! {
            line = from_host.recv(), if to_provider.is_some() => {
                let Some(line) = line.transpose()? else { to_provider.take(); continue };
                let line = if (!gates.0.is_empty() || line.contains("turn/start") || images.is_some() && (line.contains("turn/steer") || line.contains("thread/start")))
                    && let Ok(mut frame) = serde_json::from_str::<Value>(&line)
                {
                    if frame["method"] == "turn/start" {
                        questions.step(&frame);
                    }
                    if images.as_mut().map(|s| s.expand(&mut frame)).transpose()?.unwrap_or(false) || gates.review_response(&mut frame, &mode) {
                        frame.to_string()
                    } else { line }
                } else { line };
                let writer = to_provider.as_mut().expect("input is open");
                writer.write_all(line.as_bytes()).await?;
                writer.write_all(b"\n").await?;
                writer.flush().await?;
            }
            line = from_provider.next_line() => {
                let Some(line) = line? else { break };
                let line = if let Some(source) = images.as_mut().filter(|s| s.waiting())
                    && let Ok(mut frame) = serde_json::from_str::<Value>(&line)
                    && frame.get("method").is_none()
                {
                    if let Some(request) = source.replied(&mut frame)? {
                        let writer = to_provider.as_mut().context("Codex input closed")?;
                        writer.write_all(request.to_string().as_bytes()).await?;
                        writer.write_all(b"\n").await?;
                        writer.flush().await?;
                        continue;
                    }
                    frame.to_string()
                } else { line };
                model.observe(&line);
                let line = if line.contains("item/completed") || line.contains("ExitPlanMode") || line.contains("requestUserInput") {
                    rewrite(line, |frame| {
                        if let Some(delta) = questions.step(frame) {
                            *frame = delta;
                            return true;
                        }
                        gates.review_request(frame, gate.as_deref())
                    })
                } else { line };
                to_host.write_all(line.as_bytes()).await?;
                to_host.write_all(b"\n").await?;
                to_host.flush().await?;
            }
        }
    }
    drop(to_provider);
    ensure!(child.wait().await?.success(), "agent exited unsuccessfully");
    Ok(())
}

fn rewrite(line: String, edit: impl FnOnce(&mut Value) -> bool) -> String {
    if let Ok(mut frame) = serde_json::from_str(&line)
        && edit(&mut frame)
    {
        frame.to_string()
    } else {
        line
    }
}

pub enum Capture {
    Off,
    CodexText(String),
    CodexItem(String),
    OpenCode(String),
}

impl Capture {
    pub fn new(id: &str, plan: bool) -> Self {
        match (id, plan) {
            ("codex", true) => Self::CodexText(String::new()),
            ("opencode", true) => Self::OpenCode(String::new()),
            _ => Self::Off,
        }
    }

    pub fn step(&mut self, event: &mut zerune_proto::AgentEvent) -> Option<String> {
        use zerune_proto::{AgentEvent, DoneStatus};
        match event {
            AgentEvent::TextDelta { text } => {
                if text.starts_with(NATIVE_PLAN) {
                    // The single completed Codex item outranks any prior plan block. Keep
                    // its transport marker out of both the transcript and the plan shown.
                    text.drain(..NATIVE_PLAN.len());
                    if matches!(self, Self::CodexText(_) | Self::CodexItem(_)) {
                        *self = Self::CodexItem(text.trim().to_owned());
                    }
                } else if let Self::CodexText(buf) | Self::OpenCode(buf) = self {
                    buf.push_str(text);
                }
            }
            AgentEvent::Error { .. } => *self = Self::Off,
            AgentEvent::Done {
                status: DoneStatus::Completed,
                error: None,
                ..
            } => {
                return match std::mem::replace(self, Self::Off) {
                    Self::CodexItem(plan) => Some(plan),
                    Self::CodexText(buf) => proposed_block(&buf).map(str::to_owned),
                    Self::OpenCode(buf) => (!buf.trim().is_empty()).then_some(buf),
                    Self::Off => None,
                };
            }
            _ => {}
        }
        None
    }
}

// Earlier Codex versions stream standalone XML delimiter lines. Literal examples inside
// fenced Markdown, quoted tags and inline code are part of the proposal text.
fn proposed_block(text: &str) -> Option<&str> {
    enum Fence {
        Prose,
        Code(char, usize),
    }
    enum Block {
        Chat,
        Plan(usize),
    }
    let mut fence = Fence::Prose;
    let mut block = Block::Chat;
    let mut complete = None;
    let mut end = 0;
    for raw in text.split_inclusive('\n') {
        let start = end;
        end += raw.len();
        let line = raw.trim_end();
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent > 3 {
            continue;
        }
        let line = &line[indent..];
        if let Some(ch @ ('`' | '~')) = line.chars().next() {
            let count = line.chars().take_while(|c| *c == ch).count();
            if count >= 3 {
                fence = match fence {
                    Fence::Prose => Fence::Code(ch, count),
                    Fence::Code(mark, n)
                        if mark == ch && count >= n && line[count..].trim().is_empty() =>
                    {
                        Fence::Prose
                    }
                    other => other,
                };
                continue;
            }
        }
        if matches!(fence, Fence::Code(..)) {
            continue;
        }
        match (&block, line) {
            (Block::Chat, "<proposed_plan>") => block = Block::Plan(end),
            (Block::Plan(offset), "</proposed_plan>") => {
                let plan = text[*offset..start].trim();
                if !plan.is_empty() {
                    complete = Some(plan);
                }
                block = Block::Chat;
            }
            _ => {}
        }
    }
    complete
}
