//! Codex's core/src/tools/handlers/request_user_input_async.rs emits an ordinary
//! agentMessage with a Markdown fallback and structured questions. There is no
//! RPC to answer. Preserve the structure through zerune-harness's text-only stream.
use serde_json::{Value, json};
use uuid::Uuid;
use zerune_proto::{AgentEvent, RunRequest};

pub const ENV: &str = "RUNE_CODEX_QUESTION_TAG";

pub fn prepare(request: &mut RunRequest) -> String {
    // A provider's own text cannot accidentally become a form. This tag is
    // private to the driver and adapter and never reaches the provider.
    let tag = format!("\u{1e}{}\u{1f}", Uuid::new_v4());
    request.env.insert(ENV.into(), tag.clone());
    tag
}

pub enum Wire {
    Off,
    Starting(String),
    Root { tag: String, thread: String },
}

impl Wire {
    pub fn from_env() -> Self {
        std::env::var(ENV).map_or(Self::Off, Self::Starting)
    }

    pub fn step(&mut self, frame: &Value) -> Option<Value> {
        let params = &frame["params"];
        match self {
            Self::Starting(tag) if frame["method"] == "turn/start" => {
                *self = Self::Root {
                    thread: params["threadId"].as_str()?.into(),
                    tag: std::mem::take(tag),
                };
                None
            }
            Self::Root { tag, thread }
                if frame["method"] == "item/completed"
                    && params["threadId"].as_str() == Some(thread.as_str()) =>
            {
                let item = &params["item"];
                if item["type"] != "agentMessage" || item["delivery"] != "async" {
                    return None;
                }
                let questions = item["questions"].as_array()?;
                if questions.is_empty() || questions.len() > 64 {
                    return None;
                }
                let fields = questions
                    .iter()
                    .enumerate()
                    .map(|(i, q)| {
                        let title = q["title"].as_str()?.trim();
                        if title.is_empty() {
                            return None;
                        }
                        let options = match &q["options"] {
                            Value::Null => &[][..],
                            Value::Array(values) if values.iter().all(Value::is_string) => {
                                values.as_slice()
                            }
                            _ => return None,
                        };
                        Some(
                            json!({"id":format!("q{i}"),"header":format!("Question {}",i+1),
                        "question":title,"options":options,"allowCustom":true}),
                        )
                    })
                    .collect::<Option<Vec<_>>>()?;
                // Replace just the completed fallback. Started items, plain async
                // notices and child threads keep the harness's normal handling.
                Some(json!({"method":"item/agentMessage/delta","params":{
                    "threadId":thread,"turnId":params["turnId"],"itemId":item["id"],
                    "delta":format!("{tag}{}",Value::Array(fields))
                }}))
            }
            _ => None,
        }
    }
}

pub fn decode(tag: &str, event: &AgentEvent) -> Option<Value> {
    let AgentEvent::TextDelta { text } = event else {
        return None;
    };
    let fields: Value = serde_json::from_str(text.strip_prefix(tag)?).ok()?;
    Some(
        json!({"type":"asyncQuestion","request":format!("codex-async-{}",Uuid::new_v4()),
        "questions":fields}),
    )
}
