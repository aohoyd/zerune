//! Opt-in, one-shot capture for a composer terminal. Shell marks are untrusted presentation
//! data. They can provide a review candidate but never request an action or supply PTY input.

#![forbid(unsafe_code)]

mod text;

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use base64::Engine as _;
use rune_core::Waker;

use self::text::Text;
use crate::pty::{DirtyKind, Lock, Screen, SharedState, WorkerCmd};
use crate::{GhosttyKey, KeyAction, TerminalSession};

/// Leave room for formatting in a 20,000-character quote. 16,000 output scalars take
/// at most 64,000 bytes. A longer command falls back to the bounded rendered echo.
const COMMAND_BYTES: usize = 3_000;
const MARK_BYTES: usize = 4 * COMMAND_BYTES / 3 + 16;
const RESULTS: usize = 16;
// Include command and framing overhead. The remote replay buffer also allows
// at most 256 items and 64 KiB of input.
const INPUT_BYTES: usize = 64 * 1024;
const INPUT_OVERHEAD: usize = 256;

/// Server-backed sessions hand the encoded bytes off to their own connection
/// buffer. Release the input reservation as the command leaves the worker inbox.
pub(crate) fn apply_remote_cmd(
    cmd: WorkerCmd,
    screen: &mut Screen,
    shared: &SharedState,
    out_bytes: &mut Vec<u8>,
    dirty: &mut DirtyKind,
) -> bool {
    shared.capture.release(cmd.input_cost());
    crate::pty_worker::apply_worker_cmd(cmd, screen, shared, out_bytes, dirty)
}

impl WorkerCmd {
    pub(crate) fn input_cost(&self) -> usize {
        INPUT_OVERHEAD.saturating_add(match self {
            Self::Paste(text) => text.capacity(),
            Self::WriteRaw(bytes) => bytes.capacity(),
            Self::Key(key) => key.text.as_ref().map_or(0, String::capacity),
            _ => return 0,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CapturePhase {
    #[default]
    Unknown,
    Prompt,
    Awaiting,
    Running,
    Review,
    Rejected,
    Full,
}

impl CapturePhase {
    pub fn frozen(self) -> bool {
        matches!(self, Self::Full | Self::Review | Self::Rejected)
    }

    pub fn can_escape(self) -> bool {
        self == Self::Prompt || self.frozen()
    }
}

#[derive(Debug)]
pub struct CapturedCommand {
    pub command: Box<str>,
    pub output: Box<str>,
    pub exit: Option<i32>,
}

#[derive(Debug, Default)]
pub struct CaptureBatch {
    pub results: Vec<CapturedCommand>,
    /// Unsegmented output for editable review only.
    pub transcript: Option<Box<str>>,
    pub full: bool,
}

impl TerminalSession {
    /// Enable once, before attaching an inline terminal to its PTY.
    pub fn enable_capture(&self) {
        self.shared.capture.enable();
    }

    /// Install capture before the first replay bytes can reach the worker.
    pub fn spawn_captured_pty(
        server: opencode_kit::client::Server,
        pty_id: String,
        config: crate::TerminalConfig,
        waker: Waker,
    ) -> Result<Self, String> {
        // The connection holds input until the first pane measurement, even
        // when the initial snapshot already matches the composer's layout.
        let (cols, rows) = (config.cols, config.rows);
        let (cw, ch) = (config.cell_w_px, config.cell_h_px);
        let session = Self::connect_pty(server, pty_id, config, false, waker, true)?;
        session.resize(cols, rows, cw, ch);
        Ok(session)
    }

    pub fn capture_phase(&self) -> CapturePhase {
        self.shared
            .capture
            .0
            .get()
            .map_or_default(|slot| slot.lock().recording.state.phase())
    }

    pub fn capture_bytes(&self) -> usize {
        self.shared
            .capture
            .0
            .get()
            .and_then(|slot| slot.try_lock())
            .map_or(0, |capture| capture.bytes())
    }

    /// Avoid cloning oversized clipboard or IME text. The queue checks the
    /// remaining budget at enqueue time, including the actual allocation.
    pub fn input_fits(len: usize) -> bool {
        len <= INPUT_BYTES - INPUT_OVERHEAD
    }

    /// Once the shell has a partial line, no later Enter can safely submit it.
    pub fn reject_input(&self) {
        if let Some(slot) = self.shared.capture.0.get() {
            let mut capture = slot.lock();
            capture.reject_input(&self.shared);
        }
    }

    pub(crate) fn enqueue_input(&self, cmd: WorkerCmd) -> bool {
        let Some(slot) = self.shared.capture.0.get() else {
            return self.inbox.send(cmd);
        };
        let mut capture = slot.lock();
        if !capture.recording.state.accepts_input() {
            return false;
        }
        let cost = cmd.input_cost();
        let enter = match &cmd {
            WorkerCmd::Key(key) if key.action == KeyAction::Release => None,
            WorkerCmd::Key(key) => Some(
                key.key == GhosttyKey::Enter
                    || (key.ctrl && matches!(key.key, GhosttyKey::J | GhosttyKey::M)),
            ),
            WorkerCmd::WriteRaw(bytes) => Some(memchr::memchr2(b'\r', b'\n', bytes).is_some()),
            _ => Some(false),
        };
        // The channel is unbounded. Hold the reservation lock until the
        // command is queued or rejection prevents all subsequent writes.
        if cost > INPUT_BYTES.saturating_sub(capture.queued) || !self.inbox.send(cmd) {
            capture.reject_input(&self.shared);
            return false;
        }
        capture.queued += cost;
        if let Some(enter) = enter {
            capture.recording.step(Event::Input { enter });
        }
        true
    }

    /// Return false if the input budget filled while the paste was being prepared.
    pub fn try_paste(&self, text: String) -> bool {
        self.send_input(WorkerCmd::Paste(text))
    }

    /// Freeze once on return or exit. No capture data is copied into per-frame snapshots.
    pub fn take_capture(&self) -> CaptureBatch {
        let Some(slot) = self.shared.capture.0.get() else {
            return CaptureBatch::default();
        };
        let mut capture = slot.lock();
        let state = std::mem::replace(&mut capture.recording.state, State::Closed);
        let results = std::mem::take(&mut capture.recording.results);
        drop(capture);
        let full = matches!(state, State::Full);
        let transcript = state.transcript();
        CaptureBatch {
            results,
            transcript,
            full,
        }
    }
}

/// A normal tab has no capture allocation. Only the worker decodes output. Each lock scope
/// covers at most one small PTY read, even when the stream worker coalesces a large burst.
#[derive(Default)]
pub(crate) struct Slot(OnceLock<Box<Lock<Capture>>>);

impl Slot {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn unconfirmed_start(&self, code: Option<u32>) -> bool {
        self.0
            .get()
            .is_some_and(|slot| match slot.lock().recording.state {
                State::Startup => true,
                State::Unknown(_) => code != Some(0),
                _ => false,
            })
    }

    pub(crate) fn enable(&self) {
        self.0
            .get_or_init(|| Box::new(Lock::new(Capture::default())));
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn reserve_reply(&self, len: usize) -> Option<usize> {
        let cost = len.saturating_add(INPUT_OVERHEAD);
        let mut capture = self.0.get()?.lock();
        if cost > INPUT_BYTES.saturating_sub(capture.queued) {
            return None;
        }
        capture.queued += cost;
        Some(cost)
    }

    pub(crate) fn release(&self, cost: usize) {
        if cost != 0
            && let Some(slot) = self.0.get()
        {
            let mut capture = slot.lock();
            capture.queued = capture.queued.saturating_sub(cost);
        }
    }

    pub(crate) fn feed(&self, bytes: &[u8], shared: &SharedState, waker: &Waker) {
        let Some(slot) = self.0.get() else { return };
        let mut changed = false;
        for chunk in bytes.chunks(4096) {
            let mut capture = slot.lock();
            let phase = capture.recording.state.phase();
            let count = capture.recording.results.len();
            capture.feed(chunk);
            changed |= phase != capture.recording.state.phase()
                || count != capture.recording.results.len();
        }
        if changed {
            shared.generation.fetch_add(1, Ordering::Release);
            waker();
        }
    }
}

#[derive(Default)]
struct Capture {
    queued: usize,
    parser: vte::Parser<MARK_BYTES>,
    recording: Recording,
}

#[derive(Default)]
struct Recording {
    state: State,
    results: Vec<CapturedCommand>,
}

#[derive(Default)]
enum State {
    #[default]
    Startup,
    Unknown(Text),
    Unsegmented(Text),
    Review(Text),
    Rejected(Option<Box<str>>),
    Prompt,
    Editing(Text),
    Awaiting(Text),
    Running {
        command: Box<str>,
        output: Text,
    },
    Finishing {
        command: Box<str>,
        output: Text,
    },
    Full,
    Closed,
}

impl State {
    fn accepts_input(&self) -> bool {
        !matches!(self, Self::Closed) && !self.phase().frozen()
    }

    fn transcript(self) -> Option<Box<str>> {
        match self {
            Self::Unknown(text) | Self::Unsegmented(text) | Self::Review(text) => {
                Some(text.finish())
            }
            Self::Running { command, output } | Self::Finishing { command, output } => {
                Some(format!("{command}\n{}", output.finish()).into_boxed_str())
            }
            Self::Rejected(text) => text,
            _ => None,
        }
        .filter(|s| !s.trim().is_empty())
    }

    fn phase(&self) -> CapturePhase {
        match self {
            Self::Startup | Self::Unknown(_) | Self::Closed => CapturePhase::Unknown,
            Self::Prompt | Self::Editing(_) => CapturePhase::Prompt,
            Self::Awaiting(_) => CapturePhase::Awaiting,
            Self::Running { .. } | Self::Finishing { .. } | Self::Unsegmented(_) => {
                CapturePhase::Running
            }
            Self::Full => CapturePhase::Full,
            Self::Review(_) => CapturePhase::Review,
            Self::Rejected(_) => CapturePhase::Rejected,
        }
    }
}

enum Event<'a> {
    Input { enter: bool },
    RejectInput,
    Prompt,
    InputStart,
    Start(&'a [u8]),
    EndOutput,
    Done(Option<i32>),
}

impl Capture {
    fn reject_input(&mut self, shared: &SharedState) {
        if self.recording.state.accepts_input() {
            self.recording.step(Event::RejectInput);
            shared.generation.fetch_add(1, Ordering::Release);
        }
    }

    fn bytes(&self) -> usize {
        size_of::<Self>() + self.queued + self.recording.heap_bytes()
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.recording, bytes);
    }
}

impl Recording {
    fn heap_bytes(&self) -> usize {
        let pending = match &self.state {
            State::Unknown(t)
            | State::Unsegmented(t)
            | State::Review(t)
            | State::Editing(t)
            | State::Awaiting(t) => t.bytes(),
            State::Running { command, output } | State::Finishing { command, output } => {
                command.len() + output.bytes()
            }
            State::Rejected(Some(text)) => text.len(),
            _ => 0,
        };
        pending
            + self.results.capacity() * size_of::<CapturedCommand>()
            + self
                .results
                .iter()
                .map(|r| r.command.len() + r.output.len())
                .sum::<usize>()
    }

    fn text(&mut self) -> Option<&mut Text> {
        match &mut self.state {
            State::Editing(text)
            | State::Awaiting(text)
            | State::Unknown(text)
            | State::Unsegmented(text)
            | State::Running { output: text, .. } => Some(text),
            _ => None,
        }
    }

    fn step(&mut self, event: Event<'_>) {
        use State::*;
        self.state = match (std::mem::take(&mut self.state), event) {
            (state, Event::RejectInput) => Rejected(state.transcript()),
            (Unsegmented(text), Event::Prompt | Event::Done(_)) => Review(text),
            (state @ (Closed | Full | Review(_) | Rejected(_) | Unsegmented(_)), _) => state,
            (Startup, Event::Input { .. }) => Unknown(Text::default()),
            // Readline echoes typeahead after PS1 even if every key arrived
            // while the preceding command was still running.
            (Prompt | Editing(_), Event::InputStart) => Editing(Text::default()),
            (Awaiting(_), Event::InputStart) => Awaiting(Text::default()),
            (Prompt, Event::Input { enter: true }) => Awaiting(Text::default()),
            (Prompt, Event::Input { enter: false }) => Editing(Text::default()),
            (Editing(text), Event::Input { enter: true }) => Awaiting(text),
            (Running { command, output }, Event::EndOutput) => Finishing { command, output },
            (
                Running { command, output } | Finishing { command, output },
                end @ (Event::Done(_) | Event::Prompt),
            ) => {
                let exit = if let Event::Done(code) = end {
                    code
                } else {
                    None
                };
                self.results.push(CapturedCommand {
                    command,
                    output: output.finish(),
                    exit,
                });
                if self.results.len() == RESULTS {
                    Full
                } else {
                    Prompt
                }
            }
            (Awaiting(text) | Editing(text) | Unknown(text), Event::Start(raw)) => {
                Self::start(raw, text)
            }
            (Prompt | Startup, Event::Start(raw)) => Self::start(raw, Text::default()),
            // A prompt without a command-start mark is a redraw (e.g. empty Enter
            // or Ctrl+C). Its text may include the shell's prompt and suggestions.
            (_, Event::Prompt) => Prompt,
            (state, _) => state,
        };
    }

    fn start(raw: &[u8], echo: Text) -> State {
        let command = if raw.is_empty() {
            // Bash supplies only the rendered readline echo.
            if echo.blank() {
                return State::Prompt;
            }
            if !echo.fits_command(COMMAND_BYTES) {
                return State::Unsegmented(echo);
            }
            echo.finish()
        } else {
            let Some(command) = decode(raw) else {
                return State::Unsegmented(echo);
            };
            // Fish fires preexec for whitespace, even though no command runs.
            if command.trim().is_empty() {
                return State::Prompt;
            }
            command
        };
        State::Running {
            command,
            output: Text::default(),
        }
    }
}

// Let the same bounded parser consume text, terminal controls and split OSC
// sequences. Only the inline hooks' tagged marks delimit captured commands.
impl vte::Perform for Recording {
    fn print(&mut self, c: char) {
        if let Some(text) = self.text() {
            text.print(c);
        }
    }

    fn execute(&mut self, byte: u8) {
        if let Some(text) = self.text() {
            text.execute(byte);
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        if let Some(text) = self.text() {
            text.csi_dispatch(params, intermediates, ignore, action);
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _: bool) {
        let event = match params {
            [b"133", b"A", b"z"] => Event::Prompt,
            [b"133", b"B", b"z"] => Event::InputStart,
            [b"133", b"E", b"z"] => Event::EndOutput,
            [b"133", b"C", param] => {
                let Some(raw) = param.strip_prefix(b"z=") else {
                    return;
                };
                Event::Start(raw)
            }
            [b"133", b"D", code, b"z"] => {
                Event::Done(std::str::from_utf8(code).ok().and_then(|s| s.parse().ok()))
            }
            _ => return,
        };
        self.step(event);
    }
}

fn decode(raw: &[u8]) -> Option<Box<str>> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(raw).ok()?;
    if bytes.len() > COMMAND_BYTES {
        return None;
    }
    let mut command = String::from_utf8(bytes).ok()?;
    command.retain(|c| !c.is_control() || matches!(c, '\t' | '\n'));
    Some(command.into_boxed_str())
}
