use super::{Harness, STATE, picker_scope};
use crate::App;
use opencode_kit::model::ModelRef;
use serde_json::{Value, json};
use opencode_pickers::Item as ModelItem;

const GLOBAL: &str = "opencode.global.dat";

const LAST_MODEL: &str = "rune.agent.last-model";

fn draft_key(id: &str) -> String {
    format!("rune.agent.draft-model.{id}")
}

/// Snapshot the last explicit pick at creation so another tab cannot change this draft.
pub(crate) fn seed_draft_pick(s: &mut App, id: &str) {
    if !s.persists() { return; }
    let Some(record) = crate::storage::json(GLOBAL, LAST_MODEL) else { return };
    crate::storage::set_json(GLOBAL, &draft_key(id), &record);
    restore_draft_pick(s, id);
}

pub(crate) fn remember_opencode(s: &App, model: &ModelRef) {
    if super::local(s) && s.persists() {
        let record = json!({"harness":Harness::OpenCode.id(),"provider":model.provider,"model":model.id,"reasoning":model.variant});
        crate::storage::set_json(GLOBAL, LAST_MODEL, &record);
    }
}

pub(crate) fn restore_draft_pick(s: &mut App, id: &str) {
    crate::pickers::access::restore_draft(s, id);
    let saved = crate::storage::json(GLOBAL, &draft_key(id));
    let state = s.kernel.slots.get_mut(&STATE);
    if let Some(record) = saved
        && let Some(h) = record["harness"].as_str().and_then(Harness::parse)
    {
        state.drafts.insert(id.into(), h);
        state.options.insert(id.into(), record);
    } else {
        state.drafts.remove(id);
        state.options.remove(id);
    }
}

pub(crate) fn opencode_draft_model(s: &App) -> Option<ModelRef> {
    let crate::Route::Draft(id) = &*s.route else { return None };
    let state = s.kernel.slots.get(&STATE);
    if state.drafts.get(id) != Some(&Harness::OpenCode) { return None; }
    let record = state.options.get(id)?;
    Some(ModelRef {
        provider: record["provider"].as_str()?.into(),
        id: record["model"].as_str()?.into(),
        variant: record["reasoning"].as_str().unwrap_or_default().into(),
    })
}

pub(crate) fn clear_opencode_seed(s: &mut App, scope: &str) {
    if s.kernel.slots.get(&STATE).drafts.get(scope) == Some(&Harness::OpenCode) {
        clear_draft_model(s, scope);
    }
}

pub(crate) fn forget_draft_pick(s: &mut App, id: &str) {
    crate::pickers::access::forget_draft(s, id);
    clear_draft_model(s, id);
}

fn clear_draft_model(s: &mut App, id: &str) {
    let state = s.kernel.slots.get_mut(&STATE);
    state.drafts.remove(id);
    state.options.remove(id);
    if s.persists() {
        crate::storage::delete(GLOBAL, &draft_key(id));
    }
}

fn catalog_model<'a>(catalog: &'a Value, id: &str) -> Option<&'a Value> {
    catalog["models"].as_array()?.iter().find(|m| m["id"] == id)
}

impl App {
    pub(crate) fn external_picker(&self) -> bool {
        picker_scope(self).is_some_and(|(h, _, _)| h != Harness::OpenCode)
    }

    // packages/desktop/crates/session-view/src/pickers/mod.rs checks the server catalog.
    // Native picks use the harness label, while journal messages store its wire ID.
    fn model_harness(&self, provider: &str, session: Option<&str>) -> Option<Harness> {
        let harness = [Harness::Codex, Harness::Claude].into_iter()
            .find(|h| provider == h.label() || provider == h.id())?;
        let owner = session.or_else(|| session_view::TimelineHost::active_session_id(self));
        if let Some(id) = owner {
            if !super::owns_or_fixture(self, id) { return None; }
            if self.session_untracked(id).is_some_and(|i| i.agent.as_str() == Harness::OpenCode.id()) {
                return None;
            }
        } else {
            // A local draft lists both harnesses, even before either has been picked.
            if !picker_scope(self)?.2 { return None; }
        }
        Some(harness)
    }

    pub(crate) fn external_model_name(&self, model: &ModelRef, session: Option<&str>) -> Option<String> {
        let harness = self.model_harness(&model.provider, session)?;
        let label = self.kernel.slots.get(&STATE).catalogs.get(harness.id())
            .and_then(|catalog| catalog_model(catalog, &model.id))
            .and_then(|m| m["label"].as_str());
        Some(label.map_or_else(|| model.display(), str::to_owned))
    }

    pub(crate) fn has_external_effort(&self, key: &str) -> bool {
        self.external_efforts(key).is_some_and(|levels| levels.iter().any(Value::is_string))
    }

    fn external_efforts(&self, key: &str) -> Option<&[Value]> {
        let (provider, id) = key.split_once(':')?;
        let h = self.model_harness(provider, None)?;
        let catalog = self.kernel.slots.get(&STATE).catalogs.get(h.id())?;
        let levels = if id == "Default model" {
            catalog["reasoning"].as_array()
        } else {
            catalog_model(catalog, id).and_then(|m| m["reasoningLevels"].as_array())
                .or_else(|| catalog["reasoning"].as_array())
        }?;
        Some(levels)
    }
}

pub(crate) fn variants(s: &App, key: &str) -> Option<Vec<String>> {
    let variants: Vec<_> = s.external_efforts(key)?.iter().filter_map(Value::as_str).map(str::to_owned).collect();
    (!variants.is_empty()).then_some(variants)
}

pub(crate) fn opening(s: &mut App) {
    let Some((current, _, draft)) = picker_scope(s) else {
        return;
    };
    for harness in [Harness::Codex, Harness::Claude] {
        if draft || harness == current {
            super::catalog::open(s, harness);
        }
    }
}

/// Official's packages/app/src/composer/selection.ts resolves the agent separately
/// from the model provider. Native session metadata identifies the harness instead.
pub(crate) fn mode(s: &App) -> Option<&'static str> {
    let scope = match &*s.route {
        crate::Route::Session { id, .. } if super::owns_or_fixture(s, id) => id.as_str(),
        crate::Route::Draft(_) => {
            let (harness, scope, _) = picker_scope(s)?;
            if harness == Harness::OpenCode { return None; }
            scope
        }
        _ => return None,
    };
    let staged = s.composer_ext.pickers.selections.get(scope).map(|pick| pick.agent.as_str());
    Some(match staged {
        Some("plan") => "plan",
        Some("build") => "build",
        _ if s.kernel.slots.get(&STATE).options.get(scope).is_some_and(|v| v["plan"] == true) => "plan",
        _ => "build",
    })
}

pub(crate) fn model(s: &App) -> Option<ModelRef> {
    let (h, scope, draft) = picker_scope(s)?;
    if h == Harness::OpenCode {
        return None;
    }
    let options = s.kernel.slots.get(&STATE).options.get(scope);
    // Like packages/desktop/apps/desktop/src/session/composer/pickers/mod.rs
    // picker_running, use the session's model when there's no explicit pick.
    let id = options.and_then(|v| v["model"].as_str()).filter(|id| !id.is_empty())
        .or_else(|| {
            if draft { return None; }
            let model = s.session_untracked(scope)?.model.as_deref()?;
            (model.provider == h.id() && !model.id.is_empty()).then_some(model.id.as_str())
        });
    Some(ModelRef {
        provider: h.label().into(),
        id: id.unwrap_or("Default model").into(),
        variant: options
            .and_then(|v| v["reasoning"].as_str())
            .unwrap_or_default()
            .into(),
    })
}

pub(crate) fn rows(s: &App, mut rows: Vec<ModelItem>) -> Vec<ModelItem> {
    let Some((current, _, draft)) = picker_scope(s) else {
        return rows;
    };
    if !draft && current == Harness::OpenCode {
        return rows;
    }
    if !draft {
        rows.clear();
    }
    let state = s.kernel.slots.get(&STATE);
    let query = s.composer_ext.pickers.search.text.trim().to_lowercase();
    for h in [Harness::Codex, Harness::Claude] {
        if !draft && h != current {
            continue;
        }
        let models = state
            .catalogs
            .get(h.id())
            .and_then(|v| v["models"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|m| Some((m["id"].as_str()?, m["label"].as_str()?)));
        for (id, label) in models {
            if [id, label, h.label()]
                .iter()
                .any(|v| v.to_lowercase().contains(&query))
            {
                rows.push(ModelItem {
                    group: format!("rune-harness/{}", h.id()),
                    heading: h.label().into(),
                    ..ModelItem::new(format!("{}:{id}", h.label()), label)
                });
            }
        }
    }
    rows
}

pub(crate) fn pick(s: &mut App, key: &str, effort: Option<&str>) -> bool {
    let Some((current, scope, draft)) = picker_scope(s) else {
        return false;
    };
    let scope = scope.to_owned();
    let choice = [Harness::Codex, Harness::Claude].into_iter().find_map(|h| {
        let id = key.strip_prefix(h.label())?.strip_prefix(':')?;
        Some((h, id))
    });
    let Some((h, id)) = choice else {
        if draft && current != Harness::OpenCode {
            clear_draft_model(s, &scope);
        }
        return false;
    };
    if !draft && current != h {
        return false;
    }
    let keep_default = effort.is_some() && !draft && s.session_untracked(&scope)
        .and_then(|info| info.model.as_deref())
        .is_some_and(|m| m.provider == h.id() && m.id == id);
    let persist = s.persists();
    let state = s.kernel.slots.get_mut(&STATE);
    if draft {
        state.drafts.insert(scope.clone(), h);
    }
    if current != h {
        state.options.remove(&scope);
    }
    let cfg = state.options.entry(scope.clone()).or_insert_with(|| json!({}));
    let model = (id != "Default model").then_some(id);
    if let Some(effort) = effort {
        cfg["reasoning"] = json!((!effort.is_empty()).then_some(effort));
    } else if cfg["model"].as_str() != model {
        cfg["reasoning"] = Value::Null;
    }
    // An effort change on a resolved default must not pin that model.
    if !keep_default || cfg["model"].is_string() {
        cfg["model"] = json!(model);
    }
    if persist {
        let record = json!({"harness":h.id(),"model":cfg["model"],"reasoning":cfg["reasoning"]});
        crate::storage::set_json(GLOBAL, LAST_MODEL, &record);
        if draft {
            crate::storage::set_json(GLOBAL, &draft_key(&scope), &record);
        }
    }
    true
}
