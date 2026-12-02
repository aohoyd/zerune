mod capabilities;
pub(crate) use capabilities::opening as access_opening;
mod catalog;
pub(crate) mod invocations;
mod connection;
pub(crate) mod delegation;
mod history;
mod routing;
pub(crate) use routing::{offer, open_session, read_history, owns_page};
mod options;
mod timeline;
pub(crate) mod usage;
pub use connection::shutdown;

use opencode_kernel::{Feature, KernelBuilder, Slot};
use opencode_kit::model::SessionInfo;
use rune::{El, Tx};
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::palette::{Pal, kit};
use crate::{App, Route, Source};

#[derive(Clone, Copy, Default, PartialEq)]
enum Harness {
    #[default]
    OpenCode,
    Codex,
    Claude,
}

impl Harness {
    fn label(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode",
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::Codex => "codex",
            Self::Claude => "claude-code",
        }
    }
    fn parse(id: &str) -> Option<Self> {
        [Self::OpenCode, Self::Codex, Self::Claude]
            .into_iter()
            .find(|h| h.id() == id)
    }
}

#[derive(Default)]
enum Link {
    #[default]
    Initial,
    Offline,
    ReconnectAt(f64),
    Online(connection::Connection),
}

#[derive(Default)]
struct State {
    link: Link,
    usage_session: Option<(String, &'static str)>,
    invocations: invocations::Catalog,
    drafts: HashMap<String, Harness>,
    /// Approval questions are addressed to the specific provider request that issued them.
    replays: HashMap<String, history::Replay>,
    cursor: i64,
    submitting: HashMap<String, String>,
    capabilities: capabilities::Catalog,
    catalogs: HashMap<&'static str, std::sync::Arc<Value>>,
    options: HashMap<String, Value>,
}

static STATE: Slot<State> = Slot::new();
pub struct Agents;
impl Feature<App> for Agents {
    fn id(&self) -> &'static str {
        "feature.local_agents"
    }
    fn register(&self, b: &mut KernelBuilder<App>) {
        b.register_slot(&STATE);
        b.register_slot(&usage::WINDOWS);
        b.schedule(crate::tick::stage::INGEST_STREAM, "local_agents.poll", poll);
    }
}

pub fn managed(id: &str) -> bool {
    id.starts_with("ses_rune_")
}
pub(crate) fn local(s: &App) -> bool {
    crate::servers::runtime::active(s).is_sidecar()
        && matches!(
            &*s.source,
            Source::Live {
                allow_send: true,server,..
            } if server.is_local()
        )
        && s.fixture_run.stage.is_none()
}

pub fn owns(s: &App, id: &str) -> bool {
    managed(id) && local(s)
}

pub(crate) fn owns_or_fixture(s: &App, id: &str) -> bool {
    owns(s, id) || (matches!(*s.source, Source::Fixture) && managed(id))
}

/// The native agents can open a project even while the OpenCode server is unavailable.
pub fn choose_folder(s: &mut App, tx: &mut Tx) -> bool {
    if !local(s) {
        return false;
    }
    tx.open_folder(
        rune::FileDialogOptions {
            title: opencode_i18n::t!("command.project.open").into(),
            ..Default::default()
        },
        |s: &mut App, result, tx| match result {
            Ok(Some(path)) => s.new_session_in(&path.to_string_lossy(), tx),
            Err(e) => crate::status_toast::fail(s, "Could not open folder", e.to_string()),
            Ok(None) => {}
        },
    );
    true
}

fn picker_scope(s: &App) -> Option<(Harness, &str, bool)> {
    if !local(s) { return None; }
    match &*s.route {
        Route::Draft(id) => Some((s.kernel.slots.get(&STATE).drafts.get(id).copied().unwrap_or_default(), id, true)),
        Route::Session {id,..} if managed(id) => Some((Harness::parse(&s.session(id)?.agent)?, id, false)),
        _ => None,
    }
}

pub(crate) use options::{mode, model, opening, pick, rows, variants};

fn command(s: &mut App, cmd: Value) -> Result<(), String> {
    if !local(s) {
        return Err("Local agents require a writable local desktop session.".into());
    }
    if !matches!(s.kernel.slots.get(&STATE).link, Link::Online(_)) {
        let c = connection::start((*s.waker).clone(), s.kernel.slots.get(&STATE).cursor)?;
        s.kernel.slots.get_mut(&STATE).link = Link::Online(c);
    }
    let Link::Online(c) = &s.kernel.slots.get(&STATE).link else {
        unreachable!()
    };
    c.commands
        .send(cmd)
        .map_err(|_| "Agent engine disconnected".into())
}

pub fn stop(s: &mut App, id: &str) -> bool {
    if !owns(s, id) { return false; }
    if let Err(e) = command(s, json!({"id":"stop","op":"stop","session":id})) {
        crate::status_toast::fail(s, "Stop failed", e);
    }
    true
}

pub fn submit(s: &mut App, _tx: &mut Tx) -> bool {
    if !local(s) {
        return false;
    }
    let (session, harness) = match &*s.route {
        Route::Draft(id) => {
            let h = s
                .kernel
                .slots
                .get(&STATE)
                .drafts
                .get(id)
                .copied()
                .unwrap_or_default();
            if h == Harness::OpenCode {
                return false;
            }
            (
                format!("ses_rune_{}", opencode_kit::client::session_id()),
                Some(h),
            )
        }
        Route::Session { id, .. } if managed(id) => (id.clone(), None),
        _ => return false,
    };
    let text = s.composer.text.to_string();
    if text.trim().is_empty() {
        return true;
    }
    if s.composer_ext.attach.any()
        || !s.composer_ext.attach.uploads.is_empty()
        || !s.composer_ext.attach.context.is_empty()
        || s.kernel.slots.get(&crate::quote::QUOTE).any()
    {
        crate::status_toast::fail(
            s,
            "Attachment unavailable",
            "This harness currently takes text prompts.",
        );
        return true;
    }
    if s.busy(&session) {
        return true;
    }
    let message = opencode_kit::client::message_id();
    let worktree = harness.is_some() && s.draft_creates();
    let dir = if worktree {
        s.draft_project()
            .map(|p| p.directory.clone())
            .unwrap_or_default()
    } else {
        s.draft_dir().to_owned()
    };
    let base = s.draft_base().map(str::to_owned);
    if harness.is_some() && dir.is_empty() {
        crate::status_toast::say(
            s,
            "Choose a project folder",
            "The local coding agent needs a working directory.",
        );
        return true;
    }
    let scope = match &*s.route {
        Route::Draft(id) | Route::Session { id, .. } => id.clone(),
        _ => unreachable!(),
    };
    if s.kernel.slots.get(&STATE).replays.contains_key(&scope) {
        crate::status_toast::say(s, "Chat settings are loading", "Send once the session history is available.");
        return true;
    }
    if s.kernel.slots.get(&STATE).submitting.contains_key(&scope) {
        return true;
    }
    let options = s
        .kernel
        .slots
        .get(&STATE)
        .options
        .get(&scope)
        .cloned()
        .unwrap_or(Value::Null);
    let mut request = json!({"op":"send","id":{"submit":scope,"message":message,"session":session},
        "session":session,"message":message,"text":text,"model":options["model"],"reasoning":options["reasoning"],
        "access":crate::pickers::access::selected(s),"plan":mode(s) == Some("plan")});
    match invocations::encoded(s) {
        Ok(Some(encoded)) => request["encoded"] = json!(encoded),
        Ok(None) => {}
        Err(error) => {
            crate::status_toast::fail(s, "Send failed", error);
            return true;
        }
    }
    if let Some(h) = harness {
        request["op"] = json!("start");
        request["harness"] = json!(h.id());
        request["cwd"] = json!(dir);
        request["worktree"] = json!(worktree);
        request["base"] = json!(base);
    }
    if let Err(e) = command(s, request) {
        crate::status_toast::fail(s, "Send failed", e);
    } else {
        s.kernel
            .slots
            .get_mut(&STATE)
            .submitting
            .insert(scope, text);
    }
    true
}

fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    if !local(s) {
        return false;
    }
    let catalog_changed = catalog::sync(s) | capabilities::poll(s) | usage::poll(s, tx);
    if let Link::ReconnectAt(at) = s.kernel.slots.get(&STATE).link {
        if now < at {
            tx.wake_after(std::time::Duration::from_secs_f64(at - now));
            return catalog_changed;
        }
        s.kernel.slots.get_mut(&STATE).link = Link::Initial;
    }
    if matches!(s.kernel.slots.get(&STATE).link, Link::Initial) {
        s.kernel.slots.get_mut(&STATE).link = Link::Offline;
        if connection::database().is_some_and(|p| p.is_file())
            && let Err(e) = command(s, json!({"id":"list","op":"list"}))
        {
            crate::status_toast::fail(s, "Agent engine unavailable", e);
        }
    }
    let Link::Online(c) = &s.kernel.slots.get(&STATE).link else {
        return catalog_changed;
    };
    let updates: Vec<_> = c.events.try_iter().take(512).collect();
    let changed = catalog_changed || !updates.is_empty();
    if updates.len() == 512 {
        tx.wake_after(std::time::Duration::ZERO);
    }
    for update in updates {
        if invocations::received(s, &update, tx) { continue; }
        if let Some(id)=update["id"]["delete"].as_str(){
            let error=update["error"].as_str().map(|message|opencode_kit::wire_error::WireError::new("DELETE",id,
                opencode_kit::wire_error::WireKind::Shape(message.into())));
            s.session_write_replied(&json!({"kind":"delete","sessionID":id,"ok":error.is_none()}),error,tx);
            continue;
        }
        if let Some(id)=update["id"]["archive"].as_str(){
            s.archive_move_replied(id, update["id"]["archived"]==true,update.get("error").is_none(),tx);
            if let Some(error)=update["error"].as_str(){crate::status_toast::fail(s,"Archive change failed",error);}
            continue;
        }
        if let Some(session) = update["id"]["history"].as_str() {
            history::received(s, session, &update);
            continue;
        }
        if let Some(scope) = update["id"]["submit"].as_str() {
            let text = s.kernel.slots.get_mut(&STATE).submitting.remove(scope);
            if let Some(error) = update["error"].as_str() {
                crate::status_toast::fail(s, "Send failed", error);
            } else if matches!(&*s.route,Route::Draft(id)|Route::Session{id,..} if id==scope) {
                if text.as_deref() == Some(s.composer.text.as_str()) {
                    s.composer.clear();
                    s.suggest(crate::suggestions::machine::Event::Close, tx);
                }
                if let Route::Draft(_) = &*s.route
                    && let Some(id) = update["result"]["session"].as_str()
                {
                    crate::pickers::access::promote(s, scope, id);
                    s.promote_draft(id, update["result"]["cwd"].as_str().unwrap_or_default());
                    s.open_now(id, tx);
                    s.kernel.slots.get_mut(&STATE).drafts.remove(scope);
                    s.kernel.slots.get_mut(&STATE).options.remove(scope);
                }
            }
            continue;
        }
        if update["disconnected"] == true {
            s.kernel.slots.get_mut(&STATE).invocations.disconnect();
            s.kernel.slots.get_mut(&STATE).submitting.clear();
            s.kernel.slots.get_mut(&STATE).link = Link::ReconnectAt(now + 1.0);
            tx.wake_after(std::time::Duration::from_secs(1));
        } else if let Some(error) = update["error"].as_str() {
            crate::status_toast::fail(s, "Agent engine", error);
        } else if let Some(id) = update["session"].as_str() {
            let seq = update["seq"].as_i64().unwrap_or_default();
            if seq <= s.kernel.slots.get(&STATE).cursor {
                continue;
            }
            s.kernel.slots.get_mut(&STATE).cursor = seq;
            let event = &update["event"];
            let at = update["at"]
                .as_i64()
                .filter(|v| *v > 0)
                .unwrap_or(*s.now_ms);
            if event["type"]=="deleted" {
                use crate::session_menu::SessionMenuHost;
                let gone=[id.to_owned()];
                s.hide_archived(&gone);
                s.sessions.retain(|info|info.id!=id);
                s.transcripts.remove(id);
                if s.tabs.iter().any(|t|t.id==id) || s.active_session_id()==Some(id) {
                    let server=crate::servers::runtime::active(s).clone();
                    s.on_sessions_removed(&server,&gone,tx);
                }
            } else if event["type"]=="archiveChanged" {
                if event["archived"]==true {
                    if let Some(info)=s.sessions.iter_mut().find(|info|info.id==id){
                        info.archived=Some(at);let filed=info.clone();s.inbox_file(filed);
                    }
                } else {s.unarchive_session_locally(id);}
            } else if event["type"] == "created" {
                if s.session(id).is_none() {
                    let mut info = SessionInfo {
                        id: id.into(),
                        directory: event["cwd"].as_str().unwrap_or_default().into(),
                        title: event["harness"].as_str().unwrap_or_default().into(),
                        agent: event["harness"].as_str().unwrap_or_default().into(),
                        parent: event["parent"].as_str().map(str::to_owned),
                        created: at,
                        updated: at,
                        ..Default::default()
                    };
                    info.project = s
                        .project_for_session(&info)
                        .map(|p| p.id.clone())
                        .unwrap_or_default();
                    s.sessions.insert(0, info);
                }
            } else {
                history::live(s, id, &update);
                if event["type"] == "done" { usage::completed(s, tx, id); }
            }
        }
    }
    changed
}

pub fn children(s: &App, p: &Pal, parent: &str) -> Vec<El> {
    s.sessions
        .iter()
        .filter(|i| managed(&i.id) && i.parent.as_deref() == Some(parent))
        .map(|child| {
            let id = child.id.clone();
            let status = if s.pending.iter().any(|p| p.session() == id) {
                "Needs input"
            } else if s.running.contains(&id) {
                "Running"
            } else {
                "Open chat"
            };
            let label = format!("{} · {status}", child.title);
            crate::widgets::button(label, rune_kit::ButtonVariant::Neutral)
                .on_press_tx(move |app: &mut App, tx: &mut Tx| app.open(&id, tx))
                .build(kit(p))
                .key(format!("agent-child-{}", child.id))
        })
        .collect()
}
pub fn answer(s: &mut App, request: &str, action: &crate::question::reply::Action) -> bool {
    use crate::question::reply::Action;
    let Some(session) = s
        .pending
        .iter()
        .find(|p| p.id() == request && managed(p.session()))
        .map(|p| p.session().to_owned())
    else {
        return false;
    };
    let values = match action { Action::Reply(value) => Some(value), Action::Dismiss => None };
    let answers: Vec<_> = values
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(key, value)| {
            let labels = match value {
                Value::Array(labels) => labels.clone(),
                _ => vec![value.clone()],
            };
            json!({"questionId":key,"labels":labels})
        })
        .collect();
    if let Err(e) = command(
        s,
        json!({"op":"answer","id":"answer","session":session,"request":request,"answers":answers}),
    ) {
        crate::status_toast::fail(s, "Answer failed", e);
    }
    true
}

pub(crate) fn access_harness(s: &App) -> Option<&'static str> {
    picker_scope(s).filter(|(h, _, _)| *h != Harness::OpenCode).map(|(h, _, _)| h.id())
}
pub(crate) fn accepted_access(s: &App, id: &str) -> Option<opencode_kit::access::Access> {
    opencode_kit::access::Access::parse(s.kernel.slots.get(&STATE).options.get(id)?["access"].as_str()?)
}
pub(crate) fn supported_access(s: &App) -> Vec<opencode_kit::access::Access> {
    access_harness(s).and_then(|h| s.kernel.slots.get(&STATE).capabilities.get(h))
        .and_then(|v| v["access"].as_array()).into_iter().flatten()
        .filter_map(|v| opencode_kit::access::Access::parse(v.as_str()?)).collect()
}
pub(crate) fn supports_plan(s: &App) -> bool {
    access_harness(s).and_then(|h| s.kernel.slots.get(&STATE).capabilities.get(h)).is_some_and(|v| v["plan"] == true)
}
