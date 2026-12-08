//! Cached rows are installed synchronously when the model dialog opens. Discovery owns
//! its worker independently of the opening window, so closing it cannot drop a refresh.
use std::collections::HashMap;
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use serde_json::Value;

use super::{Harness, STATE, connection};
use crate::{App, storage};

type Snapshot = Option<Arc<Value>>;
enum Catalog {
    Refreshing {
        visible: Snapshot,
        listeners: Vec<rune::Waker>,
    },
    Idle(Snapshot),
}

enum Event {
    Open(Option<rune::Waker>),
    Loaded(Arc<Value>),
    Failed(Snapshot),
}

enum Effect {
    None,
    Refresh(Snapshot),
    Notify(Vec<rune::Waker>),
}

impl Catalog {
    fn visible(&self) -> Option<&Arc<Value>> {
        match self {
            Self::Refreshing { visible, .. } | Self::Idle(visible) => visible.as_ref(),
        }
    }

    fn step(&mut self, event: Event) -> Effect {
        match event {
            Event::Open(wake) => match self {
                Self::Idle(previous) => {
                    let visible = previous.clone();
                    *self = Self::Refreshing {
                        visible: visible.clone(),
                        listeners: wake.into_iter().collect(),
                    };
                    Effect::Refresh(visible)
                }
                Self::Refreshing { listeners, .. } => {
                    if let Some(w) = wake
                        && !listeners.iter().any(|old| Arc::ptr_eq(old, &w))
                    {
                        listeners.push(w);
                    }
                    Effect::None
                }
            },
            completed => {
                let Self::Refreshing { listeners, .. } = self else {
                    return Effect::None;
                };
                let notify = Effect::Notify(std::mem::take(listeners));
                *self = match completed {
                    Event::Loaded(snapshot) => Self::Idle(Some(snapshot)),
                    Event::Failed(snapshot) => Self::Idle(snapshot),
                    Event::Open(_) => unreachable!(),
                };
                notify
            }
        }
    }
}

static CATALOGS: LazyLock<Mutex<HashMap<&'static str, Catalog>>> = LazyLock::new(Default::default);
const GLOBAL: &str = "opencode.global.dat";
fn key(id: &str) -> String {
    format!("rune.agent.models.v1.{id}")
}

fn usable(value: &Value, id: &str) -> bool {
    value["harness"] == id
        && value["models"].as_array().is_some_and(|models| {
            !models.is_empty()
                && models
                    .iter()
                    .all(|m| m["id"].is_string() && m["label"].is_string())
        })
}

pub(super) fn open(s: &mut App, h: Harness) {
    let id = h.id();
    let mut catalogs = CATALOGS.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = catalogs.entry(id).or_insert_with(|| {
        let saved = storage::json(GLOBAL, &key(id))
            .filter(|v| usable(v, id) && v["context"].is_string() && v["source"] == "live");
        Catalog::Idle(saved.map(Arc::new))
    });
    let effect = entry.step(Event::Open((*s.waker).clone()));
    if let Some(snapshot) = entry.visible() {
        s.kernel
            .slots
            .get_mut(&STATE)
            .catalogs
            .insert(id, snapshot.clone());
    } else {
        s.kernel.slots.get_mut(&STATE).catalogs.remove(id);
    }
    drop(catalogs);
    if let Effect::Refresh(previous) = effect {
        std::thread::spawn(move || refresh(id, previous));
    }
}

fn refresh(id: &'static str, previous: Snapshot) {
    let reply = connection::executable()
        .and_then(|exe| Command::new(exe).args(["models", id]).output().ok())
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok());
    let mut event = Event::Failed(previous.clone());
    if let Some(reply) = reply {
        let changed = previous
            .as_ref()
            .is_some_and(|v| reply["context"].is_string() && v["context"] != reply["context"]);
        let retire = changed || reply["allowStale"] == false;
        if usable(&reply, id) && reply["source"] == "live" && reply["context"].is_string() {
            storage::set_json(GLOBAL, &key(id), &reply);
            event = Event::Loaded(Arc::new(reply));
        } else {
            if retire {
                storage::delete(GLOBAL, &key(id));
            }
            let saved = previous.filter(|v| !retire && v["source"] == "live");
            event = Event::Failed(saved.or_else(|| usable(&reply, id).then(|| Arc::new(reply))));
        }
    }
    let effect = CATALOGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_mut(id)
        .map(|catalog| catalog.step(event));
    if let Some(Effect::Notify(listeners)) = effect {
        for wake in listeners {
            wake();
        }
    }
}

pub(super) fn sync(s: &mut App) -> bool {
    // A resumed external session needs its composer effort menu before the model dialog
    // has opened (packages/app/src/composer/editor/editor.tsx).
    if let Some((harness, _, _)) = super::picker_scope(s)
        && harness != Harness::OpenCode
        && !CATALOGS.lock().unwrap_or_else(PoisonError::into_inner).contains_key(harness.id())
    {
        open(s, harness);
    }
    let catalogs = CATALOGS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut changed = false;
    for (&id, entry) in catalogs.iter() {
        let old = s.kernel.slots.untracked(&STATE).catalogs.get(id);
        match (old, entry.visible()) {
            (Some(old), Some(new)) if Arc::ptr_eq(old, new) => {}
            (_, Some(new)) => {
                s.kernel
                    .slots
                    .get_mut(&STATE)
                    .catalogs
                    .insert(id, new.clone());
                changed = true;
            }
            (Some(_), None) => {
                s.kernel.slots.get_mut(&STATE).catalogs.remove(id);
                changed = true;
            }
            _ => {}
        }
    }
    changed
}
