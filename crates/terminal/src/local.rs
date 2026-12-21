//! A short-lived local PTY. Ghostty, key encoding and publishing use the same stream
//! worker as other embedded terminals. Only the blocking OS reads and writes live apart.
#![forbid(unsafe_code)]

use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, SyncSender};
use std::thread::Builder;
use std::time::Duration;

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use rune_core::Waker;
use rune_core::time::Instant;

#[cfg(unix)]
mod interruptible;

use crate::inbox::Inbox;
use crate::pty::{SharedState, WorkerCmd, bootstrap_initial};
use crate::pty_worker::run_stream_worker;
mod stream;
pub(crate) use stream::Stream;
use crate::{SessionStatus, TerminalConfig, TerminalSession};

pub(crate) struct Local {
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    input: mpsc::Sender<(Vec<u8>, usize)>,
    consumed: SyncSender<()>,
    exit: State,
    #[cfg(unix)]
    _cancel: filedescriptor::FileDescriptor,
}

enum State {
    Live(Instant),
    Draining(Instant),
}

impl State {
    fn step(&mut self, now: Instant, exited: bool) -> bool {
        *self = match self {
            Self::Live(_) if exited => Self::Draining(now + Duration::from_millis(150)),
            Self::Live(_) => Self::Live(now + Duration::from_millis(250)),
            Self::Draining(_) => return true,
        };
        false
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        // Runs on the worker, even if a launch completed after its draft closed.
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            self.child.kill().ok();
        }
        self.child.wait().ok();
    }
}

fn size(cols: u16, rows: u16, width: u32, height: u32) -> PtySize {
    PtySize {
        cols: cols.max(1),
        rows: rows.max(1),
        pixel_width: width.try_into().unwrap_or(u16::MAX),
        pixel_height: height.try_into().unwrap_or(u16::MAX),
    }
}

impl Local {
    fn deadline(&self) -> Instant {
        match self.exit {
            State::Live(at) | State::Draining(at) => at,
        }
    }

    // A background job can inherit the slave and keep it open after shell exit.
    fn drain_expired(&mut self) -> bool {
        let now = Instant::now();
        if now < self.deadline() {
            return false;
        }
        let exited = !matches!(self.child.try_wait(), Ok(None));
        self.exit.step(now, exited)
    }

    fn exit_status(&mut self, shared: &SharedState) -> SessionStatus {
        let code = match self.child.try_wait() {
            Ok(status) => status.map(|s| s.exit_code()),
            Err(error) => return SessionStatus::Failed(error.to_string()),
        };
        // The Unix launcher can exit after spawn_command succeeded but before
        // exec. EOF alone does not establish that the shell ever ran.
        if shared.capture.unconfirmed_start(code) {
            let detail = code.map_or_else(String::new, |code| format!(" (exit {code})"));
            return SessionStatus::Failed(format!(
                "The shell closed before startup could be confirmed{detail}. Check the shell and workspace folder."
            ));
        }
        SessionStatus::Exited { code }
    }

    fn resize(&self, cols: u16, rows: u16, width: u32, height: u32) {
        self.master.resize(size(cols, rows, width, height)).ok();
    }

    fn write(&self, bytes: Vec<u8>, cost: usize) -> bool {
        self.input.send((bytes, cost)).is_ok()
    }

    fn consumed(&self) {
        self.consumed.try_send(()).ok();
    }
}

impl TerminalSession {
    /// Start off the UI thread after the caller has verified the workspace is local.
    pub fn spawn_local(
        program: &str,
        args: &[String],
        cwd: &Path,
        config: TerminalConfig,
        waker: Waker,
    ) -> Result<Self, String> {
        if !cwd.is_absolute() || !cwd.is_dir() {
            return Err("The workspace folder is unavailable.".into());
        }
        let (snapshot, shown, cursor) = bootstrap_initial(&config, None)?;
        let shared = Arc::new(SharedState::new(
            snapshot,
            SessionStatus::Connected,
            cursor,
            shown,
        ));
        let (tx, rx) = mpsc::channel();
        let inbox = Inbox::channel(tx);
        let session = Self {
            shared: shared.clone(),
            inbox: inbox.clone(),
        };
        session.enable_capture();

        let initial = size(config.cols, config.rows, config.cell_w_px, config.cell_h_px);
        let pair = native_pty_system()
            .openpty(initial)
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        let (mut reader, mut writer, cancel) = interruptible::open(&*pair.master)?;
        #[cfg(not(unix))]
        let mut reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        #[cfg(not(unix))]
        let mut writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        // portable-pty substitutes HOME when cwd disappears. Require the directory
        // again in the child before starting the user's shell. Paths stay in argv.
        #[cfg(unix)]
        let mut cmd = {
            use std::os::unix::fs::PermissionsExt;
            if !std::fs::metadata(program)
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            {
                return Err(format!(
                    "The shell is unavailable or not executable: {program}"
                ));
            }
            let mut cmd = CommandBuilder::new("/bin/sh");
            cmd.args(["-c", r#"cd -P "$1" || exit 125; shift; exec "$@""#, "sh"]);
            cmd.arg(cwd);
            cmd.arg(program);
            cmd
        };
        // Hold the resolved directory without FILE_SHARE_DELETE across the
        // portable-pty cwd check and CreateProcessW to prevent a HOME fallback.
        #[cfg(windows)]
        let resolved = cwd.canonicalize().map_err(|e| e.to_string())?;
        #[cfg(windows)]
        let cwd = resolved.as_path();
        #[cfg(windows)]
        let _directory = {
            use std::os::windows::fs::OpenOptionsExt;
            let directory = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0x1 | 0x2) // FILE_SHARE_READ | FILE_SHARE_WRITE
                .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
                .open(cwd)
                .map_err(|e| e.to_string())?;
            if !directory.metadata().is_ok_and(|m| m.is_dir()) {
                return Err("The workspace folder is unavailable.".into());
            }
            directory
        };
        #[cfg(not(unix))]
        let mut cmd = CommandBuilder::new(program);
        cmd.args(args);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        let (consumed, ack) = mpsc::sync_channel(1);
        // Every item owns part of the shared input budget until write_all completes.
        let (input, writes) = mpsc::channel::<(Vec<u8>, usize)>();
        let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
        drop(pair.slave);
        let local = Local {
            child,
            master: pair.master,
            input,
            consumed,
            exit: State::Live(Instant::now()),
            #[cfg(unix)]
            _cancel: cancel,
        };
        let errors = inbox.clone();
        let budget = Arc::clone(&shared);
        Builder::new()
            .name("terminal-input".into())
            .spawn(move || {
                for (bytes, cost) in writes {
                    let result = writer.write_all(&bytes);
                    budget.capture.release(cost);
                    if result.is_err() {
                        errors.send(WorkerCmd::Exit(None));
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Builder::new()
            .name("terminal-output".into())
            .spawn(move || {
                // At most one read outstanding, including when a hidden program floods stdout.
                let mut buf = [0; 16 * 1024];
                loop {
                    let n = match reader.read(&mut buf) {
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    if !inbox.send(WorkerCmd::Output(buf[..n].to_vec())) || ack.recv().is_err() {
                        return;
                    }
                }
                inbox.send(WorkerCmd::Exit(None));
            })
            .map_err(|e| e.to_string())?;
        Builder::new()
            .name("terminal-local".into())
            .spawn(move || {
                run_stream_worker(config, None, rx, shared, waker, Some(local));
            })
            .map_err(|e| e.to_string())?;
        Ok(session)
    }
}
