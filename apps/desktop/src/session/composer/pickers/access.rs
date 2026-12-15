//! Zeron-style access and Plan controls. OpenCode retains its agent catalog
//! (packages/app/src/composer/selection.ts); native harnesses advertise their own capabilities.
use crate::App;
#[cfg(not(target_arch = "wasm32"))]
use crate::Route;
use opencode_kernel::Slot;
use opencode_kit::access::Access;
use serde_json::Value;
use opencode_pickers::Item;
use opencode_pickers::{PickerHost, plan};
use std::collections::HashMap;

#[derive(Default)]
struct Choices {
    drafts: HashMap<String, Access>,
    staged: HashMap<(String, String), Access>,
}
static CHOICES: Slot<Choices> = Slot::new();
const STORE: &str = "opencode.global.dat";
const DEFAULTS: &str = "rune.composer.access.defaults";

fn draft_key(id: &str) -> String {
    format!("rune.composer.access.draft.{id}")
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn restore_draft(s: &mut App, id: &str) {
    let overrides = crate::storage::json(STORE, &draft_key(id));
    let choices = s.kernel.slots.get_or_default(&CHOICES);
    choices.staged.retain(|(_, scope), _| scope != id);
    if let Some(Value::Object(overrides)) = overrides {
        for (harness, value) in overrides {
            if let Some(mode) = value.as_str().and_then(Access::parse) {
                choices.staged.insert((harness, id.into()), mode);
            }
        }
    }
}

pub(crate) fn forget_draft(s: &mut App, id: &str) {
    if let Some(choices) = s.kernel.slots.try_get_mut(&CHOICES) {
        choices.staged.retain(|(_, scope), _| scope != id);
    }
    if s.persists() {
        crate::storage::delete(STORE, &draft_key(id));
    }
}

pub(super) fn restore(s: &mut App) {
    if let Some(value) = crate::storage::json(STORE, DEFAULTS)
        && let Ok(defaults) = serde_json::from_value(value)
    {
        s.kernel.slots.get_or_default(&CHOICES).drafts = defaults;
    }
}

pub(super) fn harness(_app: &App) -> Option<&'static str> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::session::agents::access_harness(_app)
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

fn mode_label(mode: Access) -> &'static str {
    match mode {
        Access::Supervised => opencode_i18n::t!("rune.composer.access.supervised"),
        Access::AutoAcceptEdits => opencode_i18n::t!("rune.composer.access.edits"),
        Access::Auto => opencode_i18n::t!("rune.composer.access.auto"),
        Access::FullAccess => opencode_i18n::t!("rune.composer.access.full"),
    }
}

pub(crate) fn selected(s: &App) -> Option<Access> {
    let h = harness(s)?;
    let choices = s.kernel.slots.try_get(&CHOICES);
    if let Some(mode) = choices.and_then(|c| c.staged.get(&(h.to_owned(), s.picker_scope()))) {
        return Some(*mode);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Route::Session { id, .. } = &*s.route {
        return Some(crate::session::agents::accepted_access(s, id).unwrap_or_default());
    }
    Some(
        choices
            .and_then(|c| c.drafts.get(h).copied())
            .unwrap_or_default(),
    )
}

pub(crate) fn stamp(s: &App) -> Option<&'static str> {
    selected(s).map(Access::id)
}

pub(super) fn label(s: &App) -> String {
    let Some(mode) = selected(s) else {
        return opencode_kit::model::capitalize(&s.selection().agent);
    };
    let access = mode_label(mode);
    let agent = s.selection().agent;
    match agent.as_str() {
        "build" | "" => access.into(),
        _ => format!("{access} · {}", opencode_kit::model::capitalize(&agent)),
    }
}

pub(super) fn rows(s: &App) -> Vec<Item> {
    let agents = &s.pickers().catalog.agents;
    let native = harness(s).is_some();
    let modes = Access::ALL.to_vec();
    #[cfg(not(target_arch = "wasm32"))]
    let modes = if native {
        crate::session::agents::supported_access(s)
    } else {
        modes
    };
    let mut rows: Vec<_> = modes
        .into_iter()
        .map(|m| Item {
            group: "access".into(),
            heading: opencode_i18n::t!("rune.composer.access.access").into(),
            note: match m {
                Access::Supervised => opencode_i18n::t!("rune.composer.access.supervisedHint"),
                Access::AutoAcceptEdits => opencode_i18n::t!("rune.composer.access.editsHint"),
                Access::Auto => opencode_i18n::t!("rune.composer.access.autoHint"),
                Access::FullAccess => opencode_i18n::t!("rune.composer.access.fullHint"),
            }
            .into(),
            ..Item::new(format!("access/{}", m.id()), mode_label(m))
        })
        .collect();
    if !native && agents.iter().any(|a| a != "build" && a != plan::AGENT) {
        rows.extend(
            agents
                .iter()
                .filter(|a| *a != plan::AGENT)
                .map(|agent| Item {
                    group: "agent".into(),
                    heading: opencode_i18n::t!("rune.composer.access.agent").into(),
                    ..Item::new(
                        format!("agent/{agent}"),
                        opencode_kit::model::capitalize(agent),
                    )
                }),
        );
    }
    #[cfg(not(target_arch = "wasm32"))]
    if native && !crate::session::agents::supports_plan(s) {
        return rows;
    }
    rows.push(plan::item());
    rows
}

pub(super) fn enabled(s: &App, key: &str) -> bool {
    if harness(s).is_some() {
        return true;
    }
    if key.starts_with("access/") {
        return false;
    }
    if key != plan::KEY {
        return true;
    }
    let next = if s.selection().agent == plan::AGENT {
        "build"
    } else {
        plan::AGENT
    };
    s.pickers().catalog.agents.iter().any(|agent| agent == next)
}

pub(super) fn choose(s: &mut App, key: &str) -> bool {
    if key == plan::KEY {
        let agent = if s.selection().agent == plan::AGENT {
            "build"
        } else {
            plan::AGENT
        };
        return s.apply_selection_for(super::Kind::Agent, agent);
    }
    if let Some(agent) = key.strip_prefix("agent/") {
        return s.apply_selection_for(super::Kind::Agent, agent);
    }
    let Some(h) = harness(s) else { return false };
    let Some(mode) = key.strip_prefix("access/").and_then(Access::parse) else {
        return false;
    };
    let scope = s.picker_scope();
    let draft = s.picker_draft();
    let persists = s.persists();
    let key = (h.to_owned(), scope.clone());
    let choices = s.kernel.slots.get_or_default(&CHOICES);
    choices.staged.insert(key, mode);
    if draft {
        choices.drafts.insert(h.into(), mode);
        if persists {
            crate::storage::update(STORE, &draft_key(&scope), |overrides| {
                overrides.insert(h.into(), Value::from(mode.id()));
            });
            crate::storage::update(STORE, DEFAULTS, |defaults| {
                defaults.insert(h.into(), Value::from(mode.id()));
            });
        }
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn promote(s: &mut App, harness: &str, from: &str, id: &str) {
    if let Some(c) = s.kernel.slots.try_get_mut(&CHOICES)
        && let Some(mode) = c.staged.remove(&(harness.into(), from.into()))
    {
        c.staged.insert((harness.into(), id.into()), mode);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn confirmed(s: &mut App, harness: &str, id: &str, mode: Option<Access>) {
    let key = (harness.to_owned(), id.to_owned());
    if let Some(c) = s.kernel.slots.try_get_mut(&CHOICES) {
        if c.staged.get(&key).copied() == mode {
            c.staged.remove(&key);
        }
    }
}

pub(crate) fn managed(s: &App, id: &str) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    if crate::session::agents::owns_or_fixture(s, id) {
        return true;
    }
    let mut at = Some(id);
    for _ in 0..32 {
        let Some(id) = at else { break };
        let Some(info) = s.session(id) else { break };
        if info.has_legacy_rules {
            return true;
        }
        at = info.parent.as_deref();
    }
    false
}

pub(super) fn checked(s: &App, key: &str) -> bool {
    if let Some(agent) = key.strip_prefix("agent/") { return agent == s.selection().agent; }
    if let Some(mode) = key.strip_prefix("access/") { return selected(s).is_some_and(|m| m.id() == mode); }
    let agent = s.selection().agent;
    plan::checked(key, &agent)
}
