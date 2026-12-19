use zerune_proto::{Model, ModelOption, ModelOptionChoice, ReasoningLevel};

pub(crate) const ULTRATHINK_PREFIX: &str = "Ultrathink:\n";

pub(crate) fn apply_ultrathink(reasoning: Option<ReasoningLevel>, text: &str) -> String {
    if reasoning == Some(ReasoningLevel::Ultrathink)
        && zerune_proto::invocation::leading_command(text).is_none()
    {
        format!("{ULTRATHINK_PREFIX}{text}")
    } else {
        text.to_owned()
    }
}

fn contains_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

pub(crate) fn supports_xhigh(model: &str) -> bool {
    contains_any(
        model,
        &[
            "fable-5", "opus-4-7", "opus-4-8", "opus-4-9", "opus-5", "opus-6", "opus-7", "opus-8",
            "opus-9", "sonnet-5", "sonnet-6", "sonnet-7", "sonnet-8", "sonnet-9",
        ],
    )
}

pub(crate) fn to_effort(
    reasoning: Option<ReasoningLevel>,
    model: Option<&str>,
) -> Option<&'static str> {
    let base = match reasoning? {
        ReasoningLevel::Ultrathink => return None,
        ReasoningLevel::Minimal | ReasoningLevel::Low => "low",
        ReasoningLevel::Medium => "medium",
        ReasoningLevel::High => "high",
        ReasoningLevel::XHigh | ReasoningLevel::Ultracode => "xhigh",
        ReasoningLevel::Max | ReasoningLevel::Ultra | ReasoningLevel::Persistent => "max",
    };
    if base == "xhigh" && !model.is_some_and(supports_xhigh) {
        return Some("max");
    }
    Some(base)
}

fn toggle(id: &str, label: &str) -> ModelOption {
    ModelOption {
        id: id.into(),
        label: label.into(),
        choices: vec![
            ModelOptionChoice {
                id: "off".into(),
                label: "Off".into(),
            },
            ModelOptionChoice {
                id: "on".into(),
                label: "On".into(),
            },
        ],
        default_choice: "off".into(),
    }
}

pub(crate) fn context_window() -> ModelOption {
    ModelOption {
        id: "contextWindow".into(),
        label: "Context Window".into(),
        choices: vec![
            ModelOptionChoice {
                id: "200k".into(),
                label: "200K".into(),
            },
            ModelOptionChoice {
                id: "1m".into(),
                label: "1M".into(),
            },
        ],
        default_choice: "200k".into(),
    }
}

fn native_1m_context_window() -> ModelOption {
    ModelOption {
        default_choice: "1m".into(),
        ..context_window()
    }
}

const FULL_LADDER: &[ReasoningLevel] = &[
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
    ReasoningLevel::Max,
    ReasoningLevel::Ultracode,
    ReasoningLevel::Ultrathink,
];

const XHIGH_LADDER: &[ReasoningLevel] = &[
    ReasoningLevel::Low,
    ReasoningLevel::Medium,
    ReasoningLevel::High,
    ReasoningLevel::XHigh,
    ReasoningLevel::Max,
    ReasoningLevel::Ultrathink,
];

fn model(
    id: &str,
    label: &str,
    description: &str,
    ladder: &[ReasoningLevel],
    options: Vec<ModelOption>,
) -> Model {
    Model {
        default: false,
        id: id.into(),
        label: label.into(),
        provider: None,
        description: (!description.is_empty()).then(|| description.into()),
        reasoning_levels: ladder.to_vec(),
        options,
    }
}

pub(crate) fn configured_models() -> Vec<Model> {
    let root = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| crate::executable::home_or_current_dir().join(".claude"));
    models_with_settings(&root.join("settings.json"))
}

pub(crate) fn fallback_models(cli: Option<&str>) -> Vec<Model> {
    let mut models = configured_models();
    models.retain(|model| !too_old_for(&model.id, cli));
    models
}

const MIN_CLI: &[(&str, &str)] = &[
    ("claude-fable-5-2", "2.1.290"),
    ("claude-fable-5-1", "2.1.257"),
    ("claude-opus-5-5", "2.1.280"),
    ("claude-opus-5", "2.1.219"),
    ("claude-opus-4-8", "2.1.154"),
    ("claude-opus-4-7", "2.1.111"),
    ("claude-sonnet-5-5", "2.1.284"),
    ("claude-haiku-5-5", "2.1.293"),
];

fn too_old_for(id: &str, cli: Option<&str>) -> bool {
    let Some(cli) = cli.and_then(|v| semver::Version::parse(v.trim()).ok()) else {
        return false;
    };
    MIN_CLI
        .iter()
        .find(|(model, _)| *model == id)
        .and_then(|(_, min)| semver::Version::parse(min).ok())
        .is_some_and(|min| cli < min)
}

fn models_with_settings(path: &std::path::Path) -> Vec<Model> {
    let mut models = static_models();
    let settings = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .unwrap_or_default();
    let ids = std::iter::once(settings.get("model")).chain(
        [
            "ANTHROPIC_MODEL",
            "ANTHROPIC_SMALL_FAST_MODEL",
            "ANTHROPIC_DEFAULT_FABLE_MODEL",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        ]
        .into_iter()
        .map(|key| settings.get("env").and_then(|env| env.get(key))),
    );
    for id in ids
        .flatten()
        .filter_map(|v| v.as_str())
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .filter(|id| !is_alias(id))
    {
        if !models.iter().any(|m| m.id == id) {
            models.push(Model {
                default: false,
                id: id.into(),
                label: id.into(),
                provider: None,
                description: None,
                reasoning_levels: FULL_LADDER.to_vec(),
                options: vec![],
            });
        }
    }
    sort_best_first(&mut models);
    models
}

fn is_alias(id: &str) -> bool {
    matches!(
        id.strip_suffix("[1m]").unwrap_or(id),
        "default" | "opus" | "sonnet" | "haiku" | "fable"
    )
}

const FAMILIES: &[&str] = &["fable", "opus", "sonnet", "haiku"];

fn family_and_version(id: &str) -> (usize, Vec<u32>) {
    let id = id.strip_suffix("[1m]").unwrap_or(id);
    let mut family = FAMILIES.len();
    let mut version = Vec::new();
    for token in id.split('-') {
        if let Some(rank) = FAMILIES.iter().position(|f| *f == token) {
            family = family.min(rank);
        } else if token.len() < 8
            && let Ok(part) = token.parse::<u32>()
        {
            version.push(part);
        }
    }
    if family == FAMILIES.len() {
        version.clear();
    }
    (family, version)
}

fn sort_best_first(models: &mut [Model]) {
    models.sort_by_cached_key(|model| {
        let (family, version) = family_and_version(&model.id);
        (family, std::cmp::Reverse(version))
    });
}





pub(super) fn with_discovered_models_for(
    mut models: Vec<Model>,
    response: &serde_json::Value,
    cli: Option<&str>,
) -> Result<Vec<Model>, crate::HarnessError> {
    fn entry_text<'a>(entry: &'a serde_json::Value, key: &str) -> Option<&'a str> {
        entry
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    }

    let entries = response
        .get("response")
        .and_then(|v| v.get("models"))
        .and_then(serde_json::Value::as_array)
        .filter(|entries| !entries.is_empty())
        .ok_or_else(|| {
            crate::HarnessError::Protocol("Claude returned an empty model catalog".into())
        })?;
    let mut concrete_labels = std::collections::HashMap::new();
    for entry in entries {
        if let Some(id) = entry_text(entry, "value")
            && entry_text(entry, "resolvedModel").is_none_or(|resolved| resolved == id)
            && let Some(label) = entry_text(entry, "displayName")
        {
            concrete_labels.entry(id).or_insert(label);
        }
    }
    let mut default = None;
    let mut valid = false;
    let mut reported = std::collections::HashSet::new();
    for entry in entries {
        let text = |key: &str| entry_text(entry, key);
        let Some(id) = text("resolvedModel").or_else(|| text("value")) else {
            continue;
        };
        let label = concrete_labels
            .get(id)
            .copied()
            .or_else(|| text("displayName"));
        if is_alias(id) {
            continue;
        }
        valid = true;
        let id = snapshot_base(id)
            .filter(|base| models.iter().any(|model| model.id == *base))
            .unwrap_or(id);
        if text("value") == Some("default") {
            default = Some(id.to_owned());
        }
        reported.insert(id.strip_suffix("[1m]").unwrap_or(id).to_owned());
        if let Some(model) = models.iter_mut().find(|model| model.id == id) {
            if model.label == model.id
                && let Some(label) = label
            {
                model.label = label.into();
            }
            continue;
        }
        let mut ladder = Vec::new();
        for effort in entry
            .get("supportedEffortLevels")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
        {
            let level = match effort {
                "low" => ReasoningLevel::Low,
                "medium" => ReasoningLevel::Medium,
                "high" => ReasoningLevel::High,
                "xhigh" => ReasoningLevel::XHigh,
                "max" => ReasoningLevel::Max,
                _ => continue,
            };
            if !ladder.contains(&level) {
                ladder.push(level);
            }
        }
        if ladder.contains(&ReasoningLevel::XHigh) {
            ladder.extend([ReasoningLevel::Ultracode, ReasoningLevel::Ultrathink]);
        }
        models.push(Model {
            default: false,
            id: id.into(),
            label: label.unwrap_or(id).into(),
            provider: None,
            description: text("description").map(str::to_owned),
            reasoning_levels: ladder,
            options: vec![],
        });
    }
    if !valid {
        return Err(crate::HarnessError::Protocol(
            "Claude returned an empty model catalog".into(),
        ));
    }
    models.retain(|model| {
        reported.contains(model.id.strip_suffix("[1m]").unwrap_or(&model.id))
            || !too_old_for(&model.id, cli)
    });
    let default = default.map(|id| match id.strip_suffix("[1m]") {
        Some(base) if models.iter().any(|m| m.id == base) => base.to_owned(),
        _ => id,
    });
    if let Some(default) = default
        && models.iter().any(|m| m.id == default)
    {
        for model in &mut models {
            model.default = model.id == default;
        }
    }
    sort_best_first(&mut models);
    Ok(models)
}

fn snapshot_base(id: &str) -> Option<&str> {
    let (base, date) = id.rsplit_once('-')?;
    (date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit())).then_some(base)
}

pub fn static_models() -> Vec<Model> {
    let mut models = vec![
        model(
            "claude-fable-5-2",
            "Fable 5.2",
            "For your toughest challenges",
            FULL_LADDER,
            vec![toggle("fastMode", "Fast Mode")],
        ),
        model(
            "claude-fable-5-1",
            "Fable 5.1",
            "Previous generation Fable",
            FULL_LADDER,
            vec![native_1m_context_window()],
        ),
        model(
            "claude-fable-5",
            "Fable 5",
            "Older generation Fable",
            FULL_LADDER,
            vec![native_1m_context_window()],
        ),
        model(
            "claude-opus-5-5",
            "Opus 5.5",
            "Best for everyday, complex tasks",
            FULL_LADDER,
            vec![native_1m_context_window(), toggle("fastMode", "Fast Mode")],
        ),
        model(
            "claude-opus-4-8",
            "Opus 4.8",
            "Previous generation Opus",
            FULL_LADDER,
            vec![toggle("fastMode", "Fast Mode")],
        ),
        model(
            "claude-opus-4-7",
            "Opus 4.7",
            "Older generation Opus",
            XHIGH_LADDER,
            vec![toggle("fastMode", "Fast Mode")],
        ),
        model(
            "claude-sonnet-5-5",
            "Sonnet 5.5",
            "Most efficient for simpler tasks",
            XHIGH_LADDER,
            vec![],
        ),
        model(
            "claude-sonnet-5",
            "Sonnet 5",
            "Previous generation Sonnet",
            XHIGH_LADDER,
            vec![native_1m_context_window()],
        ),
        model(
            "claude-haiku-5-5",
            "Haiku 5.5",
            "Fastest for quick answers",
            XHIGH_LADDER,
            vec![],
        ),
        model(
            "claude-haiku-4-5",
            "Haiku 4.5",
            "Previous generation Haiku",
            &[],
            vec![toggle("thinking", "Thinking")],
        ),
    ];
    for model in &mut models {
        model.default = model.id == "claude-opus-5-5";
    }
    models
}
