//! Selection is shared by the windows that can receive an MCP call for a session.
//! Read the authoritative binding even if this window has not polled since selection.
use crate::{
    line_comments::{review::context::Context, saved::NAMESPACE},
    storage,
};
use opencode_storage::Lookup;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, Weak};

pub(super) fn key(server: &str, session: &str) -> String {
    format!("review-binding:{server}\0{session}")
}

enum Edit {
    Set(String, Option<Arc<str>>),
    Move { from: String, to: String },
}

// Preserve operations arriving before a previous run's bindings are hydrated. A fresh
// review draft can still be submitted immediately, because reads include these edits.
static STARTUP: Mutex<Vec<Edit>> = Mutex::new(Vec::new());

fn value(key: &str) -> Lookup {
    fn lookup(edits: &[Edit], key: &str) -> Lookup {
        for (i, edit) in edits.iter().enumerate().rev() {
            match edit {
                Edit::Set(k, value) if k == key => return Lookup::Ready(value.clone()),
                Edit::Move { from, .. } if from == key => return Lookup::Ready(None),
                Edit::Move { from, to } if to == key => match lookup(&edits[..i], from) {
                    Lookup::Ready(None) => {}
                    other => return other,
                },
                _ => {}
            }
        }
        storage::plugin_value(NAMESPACE, key)
    }
    lookup(
        &STARTUP
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        key,
    )
}

pub(super) fn get(key: &str) -> Option<Context> {
    match value(key) {
        Lookup::Ready(Some(value)) => serde_json::from_str(&value).ok(),
        _ => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn exists(key: &str) -> bool {
    matches!(value(key), Lookup::Ready(Some(_)))
}

pub(super) fn unbound(key: &str) -> bool {
    matches!(value(key), Lookup::Ready(None))
}

pub(super) fn pending(key: &str) -> bool {
    matches!(value(key), Lookup::Pending)
}

// A held first submit may run once its original selection has loaded. An explicit
// selection change in any window invalidates the wait and leaves its draft intact.
static HELD_SELECTIONS: Mutex<BTreeMap<String, Arc<()>>> = Mutex::new(BTreeMap::new());

pub(super) fn wait_for(key: String) -> Weak<()> {
    let mut held = HELD_SELECTIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::downgrade(held.entry(key).or_default())
}

pub(super) fn set(key: &str, context: Option<Context>) {
    submit(Edit::Set(
        key.into(),
        context.map(|c| Arc::from(serde_json::json!(c).to_string())),
    ));
}

pub(super) fn move_to(from: String, to: String) {
    submit(Edit::Move { from, to });
}

fn submit(edit: Edit) {
    {
        let mut held = HELD_SELECTIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &edit {
            Edit::Set(key, _) => {
                held.remove(key);
            }
            Edit::Move { from, to } => {
                held.remove(from);
                held.remove(to);
            }
        }
    }
    let mut startup = STARTUP
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if storage::is_loaded(NAMESPACE) {
        for edit in startup.drain(..).chain(std::iter::once(edit)) {
            apply(edit)
        }
        drop(startup);
        storage::wake_all();
        return;
    }
    let request_load = startup.is_empty();
    startup.push(edit);
    drop(startup);
    if request_load {
        storage::load_state(
            vec![NAMESPACE.into()],
            Box::new(|| {
                for edit in STARTUP
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .drain(..)
                {
                    apply(edit);
                }
                storage::wake_all();
            }),
        );
    }
}

fn apply(edit: Edit) {
    match edit {
        Edit::Set(key, Some(value)) => storage::set(NAMESPACE, &key, value.to_string()),
        Edit::Set(key, None) => storage::delete(NAMESPACE, &key),
        Edit::Move { from, to } => {
            if let Some(value) = storage::text(NAMESPACE, &from) {
                storage::set(NAMESPACE, &to, value.to_string());
                storage::delete(NAMESPACE, &from);
            }
        }
    }
}
