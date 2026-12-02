//! Access and Plan are local harness capabilities, available before model discovery or sign-in.
use super::{STATE, connection};
use crate::App;
use serde_json::Value;
use std::process::Command;
use std::sync::mpsc::{self, TryRecvError};

#[derive(Default)]
pub(super) enum Catalog {
    #[default]
    Unread,
    Loading(mpsc::Receiver<Option<Value>>),
    Ready(Value),
}

enum Event {
    Open,
    Loaded(Value),
    Failed,
}

impl Catalog {
    fn step(&mut self, event: Event) -> Option<mpsc::Sender<Option<Value>>> {
        match (&*self, event) {
            (Self::Unread, Event::Open) => {
                let (tx, rx) = mpsc::channel();
                *self = Self::Loading(rx);
                Some(tx)
            }
            (Self::Loading(_), Event::Loaded(reply)) => {
                *self = Self::Ready(reply);
                None
            }
            (Self::Loading(_), Event::Failed) => {
                *self = Self::Unread;
                None
            }
            _ => None,
        }
    }

    pub(super) fn get(&self, id: &str) -> Option<&Value> {
        let Self::Ready(rows) = self else { return None };
        rows.as_array()?.iter().find(|r| r["id"] == id)
    }
}

pub(crate) fn opening(s: &mut App) {
    if super::access_harness(s).is_none() {
        return;
    }
    let Some(tx) = s
        .kernel
        .slots
        .get_mut(&STATE)
        .capabilities
        .step(Event::Open)
    else {
        return;
    };
    let wake = (*s.waker).clone();
    std::thread::spawn(move || {
        let reply = connection::executable()
            .and_then(|exe| Command::new(exe).arg("catalog").output().ok())
            .filter(|o| o.status.success())
            .and_then(|o| serde_json::from_slice(&o.stdout).ok());
        let _ = tx.send(reply);
        if let Some(wake) = wake {
            wake();
        }
    });
}

pub(super) fn poll(s: &mut App) -> bool {
    let Catalog::Loading(rx) = &s.kernel.slots.untracked(&STATE).capabilities else {
        return false;
    };
    let event = match rx.try_recv() {
        Ok(Some(reply)) => Event::Loaded(reply),
        Ok(None) | Err(TryRecvError::Disconnected) => Event::Failed,
        Err(TryRecvError::Empty) => return false,
    };
    s.kernel.slots.get_mut(&STATE).capabilities.step(event);
    true
}
