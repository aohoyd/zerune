//! Zeron-style access and Plan controls. OpenCode retains its agent catalog
//! (packages/app/src/composer/selection.ts); native harnesses advertise their own capabilities.
use crate::{App, Route};
use opencode_kernel::Slot;
use opencode_kit::access::{Access, current};
use serde_json::Value;
use session_view::pickers::{Item, PickerHost, plan};
use std::collections::HashMap;

#[derive(Default)]
struct Choices {
    drafts: HashMap<String, Access>,
    staged: HashMap<(String, String), Access>,
}
static CHOICES: Slot<Choices> = Slot::new();
const STORE: &str = "opencode.global.dat";
const DEFAULTS: &str = "rune.composer.access.defaults";

pub(super) fn restore(s: &mut App) {
    if let Some(value) = crate::storage::json(STORE, DEFAULTS)
        && let Ok(defaults) = serde_json::from_value(value)
    {
        s.kernel.slots.get_or_default(&CHOICES).drafts = defaults;
    }
}

fn harness(_app: &App) -> &'static str {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(id) = crate::session::agents::access_harness(_app) {
        return id;
    }
    "opencode"
}

fn owner(s: &App, h: &str) -> String {
    if h == "opencode" {
        format!("opencode/{}", crate::servers::runtime::active(s))
    } else {
        h.to_owned()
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
    let h = harness(s);
    let choices = s.kernel.slots.try_get(&CHOICES);
    if let Some(mode) = choices.and_then(|c| c.staged.get(&(owner(s, h), s.picker_scope()))) {
        return Some(*mode);
    }
    if let Route::Session { id, .. } = &*s.route {
        #[cfg(not(target_arch = "wasm32"))]
        if h != "opencode" {
            return crate::session::agents::accepted_access(s, id).or(Some(Access::Supervised));
        }
        return current(&s.session(id)?.permissions);
    }
    if h == "opencode"
        && !s.pickers().agents.is_empty()
        && !s.pickers().permission_agents.contains(&s.selection().agent)
    {
        return None;
    }
    Some(
        choices
            .and_then(|c| c.drafts.get(h).copied())
            .unwrap_or_default(),
    )
}

pub(super) fn label(s: &App) -> String {
    let access = selected(s)
        .map(mode_label)
        .unwrap_or(opencode_i18n::t!("rune.composer.access.server"));
    let agent = s.selection().agent;
    match agent.as_str() {
        "build" | "" => access.into(),
        _ => format!("{access} · {}", opencode_kit::model::capitalize(&agent)),
    }
}

pub(super) fn rows(s: &App) -> Vec<Item> {
    let agents = &s.pickers().agents;
    let native = harness(s) != "opencode";
    let mut modes = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    if native {
        modes = crate::session::agents::supported_access(s);
    }
    if !native && s.pickers().permission_agents.contains(&s.selection().agent) {
        modes.extend([
            Access::Supervised,
            Access::AutoAcceptEdits,
            Access::FullAccess,
        ]);
    }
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
    if !native && (rows.is_empty() || agents.iter().any(|a| a != "build" && a != plan::AGENT)) {
        rows.extend(agents.iter().filter(|a| *a != plan::AGENT).map(|a| Item {
            group: "agent".into(),
            heading: opencode_i18n::t!("rune.composer.access.agent").into(),
            ..Item::new(format!("agent/{a}"), opencode_kit::model::capitalize(a))
        }));
    }
    let plan = agents.iter().any(|a| a == plan::AGENT);
    #[cfg(not(target_arch = "wasm32"))]
    let plan = if native {
        crate::session::agents::supports_plan(s)
    } else {
        plan
    };
    if plan {
        rows.push(plan::item());
    }
    rows
}

fn toggle_plan(host: &mut App) -> bool {
    let agent = if host.selection().agent == plan::AGENT {
        host.pickers()
            .previous_agent
            .get(&host.picker_scope())
            .filter(|agent| {
                host.picker_local_mode().is_none() && host.pickers().agents.contains(agent)
            })
            .cloned()
            .unwrap_or_else(|| "build".into())
    } else {
        plan::AGENT.into()
    };
    host.apply_selection_for(super::Kind::Agent, &agent)
}

pub(super) fn choose(s: &mut App, key: &str) -> bool {
    if key == plan::KEY {
        return toggle_plan(s);
    }
    if let Some(agent) = key.strip_prefix("agent/") {
        return s.apply_selection_for(super::Kind::Agent, agent);
    }
    let Some(mode) = key.strip_prefix("access/").and_then(Access::parse) else {
        return false;
    };
    let h = harness(s);
    let scope = s.picker_scope();
    let draft = s.picker_draft();
    let persists = s.persists();
    let key = (owner(s, h), scope);
    let choices = s.kernel.slots.get_or_default(&CHOICES);
    choices.staged.insert(key, mode);
    if draft {
        choices.drafts.insert(h.into(), mode);
        if persists {
            crate::storage::update(STORE, DEFAULTS, |defaults| {
                defaults.insert(h.into(), Value::from(mode.id()));
            });
        }
    }
    true
}

pub(crate) fn promote(s: &mut App, from: &str, id: &str) {
    if let Some(mode) = selected(s) {
        let h = owner(s, harness(s));
        let c = s.kernel.slots.get_or_default(&CHOICES);
        c.staged.remove(&(h.clone(), from.into()));
        c.staged.insert((h, id.into()), mode);
    }
}

pub(crate) fn demote(s: &mut App, from: &str, draft: &str) {
    let h = owner(s, "opencode");
    if let Some(c) = s.kernel.slots.try_get_mut(&CHOICES)
        && let Some(mode) = c.staged.remove(&(h.clone(), from.into()))
    {
        c.staged.insert((h, draft.into()), mode);
    }
}

pub(crate) fn confirmed(s: &mut App, harness: &str, id: &str, mode: Option<Access>) {
    let key = (owner(s, harness), id.to_owned());
    if let Some(c) = s.kernel.slots.try_get_mut(&CHOICES) {
        if c.staged.get(&key).copied() == mode {
            c.staged.remove(&key);
        }
    }
}

pub(crate) fn managed(s: &App, id: &str) -> bool {
    if id.starts_with("ses_rune_") {
        return true;
    }
    let mut at = Some(id);
    for _ in 0..32 {
        let Some(id) = at else { break };
        if s.kernel
            .slots
            .try_get(&CHOICES)
            .is_some_and(|c| c.staged.contains_key(&(owner(s, "opencode"), id.into())))
        {
            return true;
        }
        let Some(info) = s.session(id) else { break };
        if current(&info.permissions).is_some() {
            return true;
        }
        at = info.parent.as_deref();
    }
    false
}
