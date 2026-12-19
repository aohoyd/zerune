use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::Path,
};
use zerune_proto::Model;

fn catalog_provider(hermes: &str) -> &str {
    match hermes {
        "openai-codex" | "openai-api" => "openai",
        "novita" => "novita-ai",
        "kimi" | "kimi-coding" | "kimi-coding-cn" | "moonshot" => "kimi-for-coding",
        "minimax-oauth" => "minimax",
        "qwen-oauth" => "alibaba",
        "ai-gateway" => "vercel",
        "opencode-zen" => "opencode",
        "kilocode" => "kilo",
        "fireworks" => "fireworks-ai",
        "gemini" => "google",
        "xai-oauth" => "xai",
        "meta-ai" => "meta",
        other => other,
    }
}

pub(super) fn runnable<'a>(id: &str, ids: impl IntoIterator<Item = &'a str>) -> bool {
    let Some(model) = id.strip_prefix("auto:") else {
        return true;
    };
    let mut concrete = ids
        .into_iter()
        .filter_map(|other| other.split_once(':'))
        .filter(|(provider, _)| *provider != "auto")
        .peekable();
    concrete.peek().is_none() || concrete.any(|(_, served)| served == model)
}

pub(super) fn keep_runnable(models: &mut Vec<Model>) {
    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    models.retain(|m| runnable(&m.id, ids.iter().map(String::as_str)));
}

pub(super) fn chosen_for_none(session: &serde_json::Value, active: Option<&str>) -> Option<String> {
    let models = session.get("models")?;
    let ids: Vec<&str> = models
        .get("availableModels")?
        .as_array()?
        .iter()
        .filter_map(|m| m.get("modelId").and_then(serde_json::Value::as_str))
        .collect();
    if let Some(current) = models.get("currentModelId").and_then(serde_json::Value::as_str)
        && ids.contains(&current)
        && runnable(current, ids.iter().copied())
    {
        return Some(current.to_owned());
    }
    let ok = |id: &&&str| runnable(id, ids.iter().copied());
    active
        .and_then(|active| {
            ids.iter()
                .filter(ok)
                .find(|id| id.split_once(':').is_some_and(|(provider, _)| provider == active))
        })
        .or_else(|| ids.iter().find(ok))
        .map(|id| (*id).to_owned())
}

pub(super) fn mark_default(models: &mut [Model], chosen: Option<&str>) {
    for model in models.iter_mut() {
        model.default = Some(model.id.as_str()) == chosen;
    }
}

pub(super) async fn active_provider() -> Option<String> {
    active_provider_in(&hermes_home()).await
}

async fn active_provider_in(home: &Path) -> Option<String> {
    let bytes = tokio::fs::read(home.join("auth.json")).await.ok()?;
    if bytes.len() > MAX_AUTH_BYTES {
        return None;
    }
    let auth: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    auth.get("active_provider")?
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
}

const MAX_AUTH_BYTES: usize = 4 << 20;

fn hermes_home() -> std::path::PathBuf {
    crate::model_context::root(
        "HERMES_HOME",
        crate::executable::home_or_current_dir().join(".hermes"),
    )
}

pub(super) fn fold_context_variants(models: &mut Vec<Model>) {
    const SUFFIX: &str = "-900k";
    let ids: HashSet<String> = models.iter().map(|m| m.id.clone()).collect();
    let folded: HashSet<String> = ids
        .iter()
        .filter(|id| {
            id.strip_suffix(SUFFIX)
                .is_some_and(|base| ids.contains(base))
        })
        .cloned()
        .collect();
    if folded.is_empty() {
        return;
    }
    models.retain(|m| !folded.contains(&m.id));
    for model in models.iter_mut() {
        if folded.contains(&format!("{}{SUFFIX}", model.id))
            && !model.options.iter().any(|o| o.id == "contextWindow")
        {
            model.options.push(zerune_proto::ModelOption {
                id: "contextWindow".into(),
                label: "Context Window".into(),
                choices: vec![
                    zerune_proto::ModelOptionChoice {
                        id: "272k".into(),
                        label: "272K".into(),
                    },
                    zerune_proto::ModelOptionChoice {
                        id: "900k".into(),
                        label: "900K".into(),
                    },
                ],
                default_choice: "272k".into(),
            });
        }
    }
}

pub(super) fn name_models(models: &mut [Model]) {
    name_models_from(models, &hermes_home().join("models_dev_cache.json"));
}

const MAX_CATALOG_BYTES: u64 = 64 << 20;

type Names = HashMap<String, HashMap<String, String>>;

fn name_models_from(models: &mut [Model], catalog: &Path) {
    let mut wanted: HashMap<String, HashSet<String>> = HashMap::new();
    for (provider, id) in models.iter().filter_map(named_by_id) {
        let keys = wanted
            .entry(catalog_provider(provider).to_owned())
            .or_default();
        keys.insert(id.replace('.', "-"));
        keys.insert(id.to_owned());
    }
    if wanted.is_empty() {
        return;
    }
    let file = match crate::bounded_file::open(catalog, MAX_CATALOG_BYTES) {
        Ok((file, _)) => file,
        Err(err) => {
            if err.kind() != std::io::ErrorKind::NotFound {
                tracing::debug!(
                    error = %err,
                    "Hermes's model catalog isn't a file of a usable size; models keep their ids"
                );
            }
            return;
        }
    };
    let mut reader = serde_json::Deserializer::from_reader(std::io::BufReader::with_capacity(
        64 * 1024,
        std::io::Read::take(file, MAX_CATALOG_BYTES),
    ));
    let names = match (Catalog { wanted: &wanted }).deserialize(&mut reader) {
        Ok(names) => names,
        Err(error) => {
            tracing::debug!(%error, "Hermes's model catalog didn't parse; models keep their ids");
            return;
        }
    };
    for model in models.iter_mut() {
        let Some((provider, id)) = named_by_id(model) else {
            continue;
        };
        let Some(listed) = names.get(catalog_provider(provider)) else {
            continue;
        };
        let name = listed
            .get(id)
            .or_else(|| listed.get(&id.replace('.', "-")))
            .cloned();
        if let Some(name) = name {
            model.label = name;
        }
    }
}

struct Catalog<'a> {
    wanted: &'a HashMap<String, HashSet<String>>,
}

impl<'de> DeserializeSeed<'de> for Catalog<'_> {
    type Value = Names;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Names, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Catalog<'_> {
    type Value = Names;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a models.dev catalog")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Names, A::Error> {
        let mut names = Names::new();
        while let Some(provider) = map.next_key_seed(pick(|k| self.wanted.contains_key(k)))? {
            match provider.and_then(|p| Some((self.wanted.get(&p)?, p))) {
                Some((keys, provider)) => {
                    let found = map.next_value_seed(Provider { keys })?;
                    if !found.is_empty() {
                        names.insert(provider, found);
                    }
                }
                None => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(names)
    }
}

struct Pick<F>(F);

fn pick<F: Fn(&str) -> bool>(wants: F) -> Pick<F> {
    Pick(wants)
}

impl<'de, F: Fn(&str) -> bool> DeserializeSeed<'de> for Pick<F> {
    type Value = Option<String>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<String>, D::Error> {
        d.deserialize_str(self)
    }
}

impl<'de, F: Fn(&str) -> bool> Visitor<'de> for Pick<F> {
    type Value = Option<String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a key")
    }
    fn visit_str<E>(self, key: &str) -> Result<Option<String>, E> {
        Ok((self.0)(key).then(|| key.to_owned()))
    }
}

struct Provider<'a> {
    keys: &'a HashSet<String>,
}

impl<'de> DeserializeSeed<'de> for Provider<'_> {
    type Value = HashMap<String, String>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Provider<'_> {
    type Value = HashMap<String, String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a models.dev provider")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut found = HashMap::new();
        while let Some(field) = map.next_key_seed(pick(|k| k == "models"))? {
            if field.is_some() {
                found = map.next_value_seed(Models { keys: self.keys })?;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(found)
    }
}

struct Models<'a> {
    keys: &'a HashSet<String>,
}

impl<'de> DeserializeSeed<'de> for Models<'_> {
    type Value = HashMap<String, String>;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Models<'_> {
    type Value = HashMap<String, String>;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a provider's models")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        #[derive(serde::Deserialize)]
        struct Entry {
            #[serde(default)]
            name: Option<String>,
        }
        let mut found = HashMap::new();
        while let Some(key) = map.next_key_seed(pick(|k| self.keys.contains(k)))? {
            if let Some(key) = key {
                let name = map
                    .next_value::<Entry>()?
                    .name
                    .map(|n| n.trim().to_owned())
                    .filter(|n| !n.is_empty());
                if let Some(name) = name {
                    found.insert(key, name);
                }
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(found)
    }
}

fn named_by_id(model: &Model) -> Option<(&str, &str)> {
    let provider = model.provider.as_ref()?;
    let (_, id) = model.id.split_once(':')?;
    (model.label == id).then_some((provider.id.as_str(), id))
}
