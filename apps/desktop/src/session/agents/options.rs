use super::{Harness, STATE, picker_scope};
use crate::App;
use opencode_kit::model::ModelRef;
use serde_json::{Value, json};
use session_view::pickers::Item as ModelItem;

pub(crate) fn variants(s: &App, key: &str) -> Option<Vec<String>> {
    let (current, _, draft) = picker_scope(s)?;
    let (provider, id) = key.split_once(':')?;
    let h = [Harness::Codex, Harness::Claude]
        .into_iter()
        .find(|h| h.label() == provider && (draft || *h == current))?;
    let catalog = s.kernel.slots.get(&STATE).catalogs.get(h.id())?;
    let levels = if id == "Default model" {
        catalog["reasoning"].as_array()
    } else {
        let model = catalog["models"]
            .as_array()?
            .iter()
            .find(|m| m["id"] == id)?;
        model["reasoningLevels"]
            .as_array()
            .or_else(|| catalog["reasoning"].as_array())
    };
    Some(
        levels
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    )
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
        crate::Route::Session { id, .. } if super::managed(id) => id.as_str(),
        crate::Route::Draft(_) => {
            let (harness, scope, _) = picker_scope(s)?;
            if harness == Harness::OpenCode {
                return None;
            }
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
    let (h, scope, _) = picker_scope(s)?;
    if h == Harness::OpenCode {
        return None;
    }
    let options = s.kernel.slots.get(&STATE).options.get(scope);
    Some(ModelRef {
        provider: h.label().into(),
        id: options
            .and_then(|v| v["model"].as_str())
            .unwrap_or("Default model")
            .into(),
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
    let state = s.kernel.slots.get_mut(&STATE);
    let choice = [Harness::Codex, Harness::Claude].into_iter().find_map(|h| {
        let id = key.strip_prefix(h.label())?.strip_prefix(':')?;
        Some((h, id))
    });
    let Some((h, id)) = choice else {
        if draft {
            state.drafts.remove(&scope);
            state.options.remove(&scope);
        }
        return false;
    };
    if !draft && current != h {
        return false;
    }
    if draft {
        state.drafts.insert(scope.clone(), h);
    }
    if current != h {
        state.options.remove(&scope);
    }
    let cfg = state.options.entry(scope).or_insert_with(|| json!({}));
    let model = (id != "Default model").then_some(id);
    if let Some(effort) = effort {
        cfg["reasoning"] = json!((!effort.is_empty()).then_some(effort));
    } else if cfg["model"].as_str() != model {
        cfg["reasoning"] = Value::Null;
    }
    cfg["model"] = json!(model);
    true
}
