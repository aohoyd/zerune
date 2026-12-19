use super::{normalize::string, rpc::Client};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};
use tokio::{
    sync::oneshot,
    task::{AbortHandle, JoinSet},
};
use zerune_proto::{UserInputAnswer, UserInputQuestion};
pub(crate) type Input =
    dyn Fn(Vec<UserInputQuestion>) -> oneshot::Receiver<Vec<UserInputAnswer>> + Send + Sync;
pub(crate) struct Dialogs {
    label: &'static str,
    pub input: Option<Arc<Input>>,
    tasks: JoinSet<()>,
    open: Arc<Mutex<Vec<Value>>>,
    aborts: HashMap<String, AbortHandle>,
}
impl Default for Dialogs {
    fn default() -> Self {
        Self::new("Pi")
    }
}
impl Dialogs {
    pub fn new(label: &'static str) -> Self {
        Self {
            label,
            input: None,
            tasks: JoinSet::new(),
            open: Arc::default(),
            aborts: HashMap::new(),
        }
    }
    pub fn request(&mut self, client: Client, frame: &Value) {
        let method = string(frame, "method").to_owned();
        if method == "cancel" {
            let target = string(frame, "targetId");
            self.lock()
                .retain(|pending| pending.as_str() != Some(target));
            if let Some(task) = self.aborts.remove(target) {
                task.abort();
            }
            return;
        }
        if method == "form" {
            let _ = client.send(json!({
                "type":"extension_ui_response","id":frame["id"],"cancelled":true,"timedOut":true
            }));
            return;
        }
        if !matches!(method.as_str(), "select" | "confirm" | "input" | "editor") {
            return;
        }
        while self.tasks.try_join_next().is_some() {}
        self.aborts.retain(|_, task| !task.is_finished());
        let id = frame["id"].clone();
        let Some(input) = &self.input else {
            let _ = client.send(json!({"type":"extension_ui_response","id":id,"cancelled":true}));
            return;
        };
        let options = if method == "confirm" {
            vec!["Yes".into(), "No".into()]
        } else {
            frame["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        };
        let title = string(frame, "title");
        let message = string(frame, "message");
        let question = UserInputQuestion {
            note: None,
            id: uuid::Uuid::new_v4().to_string(),
            header: self.label.into(),
            question: if message.is_empty() {
                title.into()
            } else {
                format!("{title}\n{message}")
            },
            options: options.clone(),
            multi_select: false,
            prefill: frame["prefill"].as_str().map(str::to_owned),
            multiline: method == "editor",
        };
        let timeout = match frame["timeout"].as_f64() {
            Some(ms) if ms < 0.0 => {
                let _ =
                    client.send(json!({"type":"extension_ui_response","id":id,"cancelled":true}));
                return;
            }
            Some(ms) if ms > 0.0 => std::time::Duration::try_from_secs_f64(ms / 1000.0).ok(),
            _ => None,
        };
        let question_id = question.id.clone();
        let answer = (input)(vec![question]);
        self.lock().push(id.clone());
        let open = Arc::clone(&self.open);
        let key = string(frame, "id").to_owned();
        let task = self.tasks.spawn(async move {
            let deadline = async {
                match timeout {
                    Some(timeout) => tokio::time::sleep(timeout).await,
                    None => std::future::pending().await,
                }
            };
            let answers =
                tokio::select! { result=answer=>result.unwrap_or_default(),_=deadline=>vec![] };
            let value = answers
                .iter()
                .find(|a| a.question_id == question_id)
                .and_then(|a| a.labels.first());
            let mut response = json!({"type":"extension_ui_response","id":id});
            match (method.as_str(), value) {
                ("confirm", Some(value)) if options.contains(value) => {
                    response["confirmed"] = json!(value == "Yes")
                }
                ("select", Some(value)) if options.contains(value) => {
                    response["value"] = json!(value)
                }
                ("input" | "editor", Some(value)) => response["value"] = json!(value),
                _ => response["cancelled"] = json!(true),
            }
            let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(index) = open.iter().position(|pending| *pending == id) {
                open.remove(index);
                let _ = client.send(response);
            }
        });
        self.aborts.insert(key, task);
    }
    pub fn cancel(&mut self, client: &Client) {
        self.aborts.clear();
        self.tasks.abort_all();
        for id in std::mem::take(&mut *self.lock()) {
            let _ = client.send(json!({"type":"extension_ui_response","id":id,"cancelled":true}));
        }
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Value>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
