//! The stream worker also serves panes without a child process. Only a local
//! PTY forwards replies and keeps input charged until the writer consumes it.
use rune_core::{Waker, time::Instant};

use super::Local;
use crate::pty::{DirtyKind, Screen, SessionStatus, SharedState, WorkerCmd};
use crate::pty_worker::apply_worker_cmd;

pub(crate) struct Stream {
    local: Option<Local>,
    sink: Vec<u8>,
    cost: usize,
}

impl Stream {
    pub(crate) fn new(local: Option<Local>) -> Self {
        Self {
            local,
            sink: Vec::new(),
            cost: 0,
        }
    }

    pub(crate) fn exited(&mut self) -> bool {
        self.local.as_mut().is_some_and(Local::drain_expired)
    }

    pub(crate) fn deadline(&self, screen: Option<Instant>) -> Option<Instant> {
        screen
            .into_iter()
            .chain(self.local.as_ref().map(Local::deadline))
            .min()
    }

    pub(crate) fn resize(&self, cols: u16, rows: u16, width: u32, height: u32) {
        if let Some(pty) = &self.local {
            pty.resize(cols, rows, width, height);
        }
    }

    pub(crate) fn output(&mut self, replies: Vec<u8>, shared: &SharedState) {
        if let Some(pty) = &self.local {
            if !replies.is_empty()
                && let Some(n) = shared.capture.reserve_reply(replies.len())
            {
                self.cost += n;
                self.sink.extend_from_slice(&replies);
            }
            pty.consumed();
        }
    }

    pub(crate) fn apply(
        &mut self,
        cmd: WorkerCmd,
        screen: &mut Screen,
        shared: &SharedState,
        waker: &Waker,
        dirty: &mut DirtyKind,
    ) -> bool {
        let Some(pty) = &mut self.local else {
            return apply_worker_cmd(cmd, screen, shared, &mut self.sink, dirty);
        };
        if matches!(cmd, WorkerCmd::Exit(_)) {
            shared.set_status(pty.exit_status(shared));
            screen.last(shared, waker);
            return false;
        }
        let prepaid = cmd.input_cost();
        self.cost += prepaid;
        let before = self.sink.len();
        if !apply_worker_cmd(cmd, screen, shared, &mut self.sink, dirty) {
            return false;
        }
        if prepaid == 0 && self.sink.len() > before {
            match shared.capture.reserve_reply(self.sink.len() - before) {
                Some(n) => self.cost += n,
                None => self.sink.truncate(before),
            }
        }
        true
    }

    pub(crate) fn flush(&mut self, shared: &SharedState) -> bool {
        let cost = std::mem::take(&mut self.cost);
        if let Some(pty) = &self.local
            && !self.sink.is_empty()
        {
            if !pty.write(std::mem::take(&mut self.sink), cost) {
                shared.set_status(SessionStatus::Failed("Terminal input unavailable".into()));
                return false;
            }
        } else {
            self.sink.clear();
            shared.capture.release(cost);
        }
        true
    }
}
