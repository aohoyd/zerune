//! Native composer completions follow Zeron's apps/zgx/ui/screens/chat/invocations.luau.
//! Rune editor pills own the byte ranges, including across undo and surrounding edits.
use super::{Harness, STATE, command, picker_scope};
use crate::suggestions::machine::{self, Popover};
use crate::{App, slash::Item};
use rune::Tx;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    harness: &'static str,
    cwd: String,
    prefix: char,
}

#[derive(Default)]
enum View {
    #[default]
    Closed,
    Loading(Key, String),
    Ready(Key),
    Failed(Key),
}

impl View {
    fn key(&self) -> Option<&Key> {
        match self {
            Self::Closed => None,
            Self::Loading(key, _) | Self::Ready(key) | Self::Failed(key) => Some(key),
        }
    }
}

enum Event {
    Open(Key),
    Close,
    Reply(String, Result<Vec<Item>, String>),
}

enum Effect {
    None,
    Fetch(Key, String),
    Loaded,
    Error(String),
}

#[derive(Default)]
pub(super) struct Catalog {
    view: View,
    cached: HashMap<Key, Vec<Item>>,
    revision: u64,
}

impl Catalog {
    fn step(&mut self, event: Event) -> Effect {
        match event {
            Event::Close => self.view = View::Closed,
            Event::Open(key) if self.view.key() != Some(&key) => {
                let id = opencode_kit::client::message_id();
                self.view = View::Loading(key.clone(), id.clone());
                return Effect::Fetch(key, id);
            }
            Event::Reply(id, result) => {
                let View::Loading(key, pending) = &self.view else {
                    return Effect::None;
                };
                if *pending != id {
                    return Effect::None;
                }
                let key = key.clone();
                match result {
                    Ok(items) => {
                        self.cached.insert(key.clone(), items);
                        self.revision = self.revision.wrapping_add(1);
                        self.view = View::Ready(key);
                        return Effect::Loaded;
                    }
                    Err(error) => {
                        self.view = View::Failed(key);
                        return Effect::Error(error);
                    }
                }
            }
            Event::Open(_) => {}
        }
        Effect::None
    }

    pub(super) fn disconnect(&mut self) {
        self.step(Event::Close);
    }
}

fn native(s: &App) -> bool {
    picker_scope(s).is_some_and(|(h, _, _)| h != Harness::OpenCode)
}

fn skill_trigger(s: &App) -> Option<(usize, &str)> {
    if !native(s) {
        return None;
    }
    let before = s.composer.text.get(..s.composer.range().1)?;
    let start = before.rfind('$')?;
    let query = &before[start + 1..];
    if before[..start]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace())
        || query.chars().any(char::is_whitespace)
        || s.composer.pills().any(|(range, _)| range.contains(&start))
    {
        return None;
    }
    Some((start, query))
}

pub(crate) fn suggest_input(s: &mut App, tx: &mut Tx) -> bool {
    let Some((_, query)) = skill_trigger(s) else {
        return false;
    };
    let query = query.to_owned();
    s.suggest(
        machine::Event::Input {
            context: None,
            context_open: None,
            directory: None,
            command: Some(&query),
        },
        tx,
    );
    true
}

pub(crate) fn prefix(s: &App) -> char {
    if !matches!(
        s.kernel.slots.get(&crate::suggestions::SUGGEST).state,
        Popover::CommandMenu(_)
    ) && skill_trigger(s).is_some()
    {
        '$'
    } else {
        '/'
    }
}

fn key(s: &App) -> Option<Key> {
    let (h, _, draft) = picker_scope(s)?;
    if h == Harness::OpenCode {
        return None;
    }
    let cwd = if draft && s.draft_creates() {
        s.draft_project()
            .map(|p| p.directory.clone())
            .unwrap_or_default()
    } else {
        s.composer_directory()
    };
    Some(Key {
        harness: h.id(),
        cwd,
        prefix: prefix(s),
    })
}

/// Like packages/desktop/features/composer-input/src/slash.rs on a successful
/// command fetch, invalidate the projected rows before refreshing the selection.
pub(crate) fn projection_stamp(s: &App) -> Option<u64> {
    let key = key(s)?;
    let mut stamp = DefaultHasher::new();
    key.hash(&mut stamp);
    s.kernel.slots.get(&STATE).invocations.revision.hash(&mut stamp);
    Some(stamp.finish().max(1))
}

pub(crate) fn items(s: &App) -> Option<Vec<Item>> {
    let key = key(s)?;
    Some(
        s.kernel
            .slots
            .get(&STATE)
            .invocations
            .cached
            .get(&key)
            .cloned()
            .unwrap_or_default(),
    )
}

pub(crate) fn empty(s: &App) -> &'static str {
    match &s.kernel.slots.get(&STATE).invocations.view {
        View::Loading(k, _) if key(s).as_ref() == Some(k) => opencode_i18n::t!("common.loading"),
        View::Failed(k) if key(s).as_ref() == Some(k) => "Could not load suggestions",
        _ => opencode_i18n::t!("ui.promptInput.noMatchingItems"),
    }
}

pub(crate) fn poll(s: &mut App) -> Option<bool> {
    if s.kernel.slots.get(&crate::suggestions::SUGGEST).state.commands().is_none() {
        if !matches!(s.kernel.slots.get(&STATE).invocations.view, View::Closed) {
            s.kernel.slots.get_mut(&STATE).invocations.step(Event::Close);
        }
        return None;
    }
    let current = key(s);
    let catalog = &s.kernel.slots.get(&STATE).invocations;
    let desired = current.as_ref();
    if catalog.view.key() == desired {
        return current.map(|_| false);
    }
    let event = desired.cloned().map_or(Event::Close, Event::Open);
    let effect = s.kernel.slots.get_mut(&STATE).invocations.step(event);
    if let Effect::Fetch(key, id) = effect {
        let session = picker_scope(s).and_then(|(_, id, draft)| (!draft).then_some(id));
        let request = json!({"op":"invocations","id":{"invocations":id},"harness":key.harness,
            "cwd":key.cwd,"session":session,"skills":key.prefix == '$'});
        if let Err(error) = command(s, request) {
            s.kernel
                .slots
                .get_mut(&STATE)
                .invocations
                .step(Event::Reply(id, Err(error.clone())));
            crate::status_toast::fail(s, "Could not load suggestions", error);
        }
    }
    current.map(|_| true)
}

pub(super) fn received(s: &mut App, update: &Value, tx: &mut Tx) -> bool {
    let Some(id) = update["id"]["invocations"].as_str() else {
        return false;
    };
    let result = update["result"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let name = row["name"].as_str()?.to_owned();
                    Some(Item::external(row["link"].as_str()?.into(), name, row["description"].as_str()?.into()))
                })
                .collect()
        })
        .ok_or_else(|| {
            update["error"]
                .as_str()
                .unwrap_or("Invalid catalog response")
                .to_owned()
        });
    let effect = s
        .kernel
        .slots
        .get_mut(&STATE)
        .invocations
        .step(Event::Reply(id.into(), result));
    match effect {
        Effect::Loaded => s.refresh_suggestions(tx),
        Effect::Error(error) => crate::status_toast::fail(s, "Could not load suggestions", error),
        _ => {}
    }
    true
}

pub(crate) fn pick(s: &mut App, link: &str, menu: bool) -> bool {
    let Some(mut key) = key(s) else { return false };
    if menu {
        key.prefix = '/';
    }
    let Some(row) = s
        .kernel
        .slots
        .get(&STATE)
        .invocations
        .cached
        .get(&key)
        .and_then(|rows| rows.iter().find(|r| r.id == link))
    else {
        return true;
    };
    let label = format!("{}{}", key.prefix, row.name);
    let range = if menu {
        0..0
    } else if key.prefix == '$' {
        let Some((start, _)) = skill_trigger(s) else {
            return true;
        };
        start..s.composer.range().1
    } else {
        0..s.composer.text.len()
    };
    s.composer
        .replace_with_pill(range, format!("invoke:{}:{link}", key.harness), &label);
    s.composer.insert(" ");
    true
}

pub(super) fn encoded(s: &App) -> Result<Option<String>, &'static str> {
    let mut parts = s
        .composer
        .pills()
        .filter_map(|(range, id)| Some((range, id.strip_prefix("invoke:")?)))
        .peekable();
    if parts.peek().is_none() {
        return Ok(None);
    }
    let (h, _, _) = picker_scope(s).ok_or("The session’s harness is unavailable.")?;
    let prefix = format!("{}:", h.id());
    let mut encoded = String::new();
    let mut end = 0;
    for (range, link) in parts {
        encoded.push_str(&s.composer.text[end..range.start]);
        encoded.push_str(
            link.strip_prefix(&prefix)
                .ok_or("Pick the command or skill again for the selected harness.")?,
        );
        end = range.end;
    }
    encoded.push_str(&s.composer.text[end..]);
    Ok(Some(encoded))
}
