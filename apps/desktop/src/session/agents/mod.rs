mod attachments;
pub(crate) mod starting;
mod capabilities;
pub(crate) use capabilities::{
    accepted_access, access_harness, opening as access_opening, supported_access, supports_plan,
};
mod catalog;
pub(crate) mod invocations;
mod connection;
pub(crate) mod integrations;
#[cfg(not(target_arch="wasm32"))]
pub(crate) mod migrate;
pub(crate) mod worktrees;
pub(crate) mod checkout_tabs;
pub(crate) mod startup_candidates;
pub(crate) mod watch_activity;
pub(crate) mod saved_review;
pub(crate) mod turn_review;
mod review_findings;
pub(crate) mod queue;
mod plan;
pub(crate) mod delegation;
mod history;
mod sidebar;
pub(crate) use sidebar::request_children;
mod routing;
pub(crate) use routing::{lookup_link, offer, prepare_journal_open, read_history};
mod options;
mod timeline;
mod ownership;
pub(crate) mod native_sessions;
pub(crate) mod references;
pub(crate) mod subagents;
mod subagent_scenes;
mod usage_scenes;
#[cfg(all(not(target_arch = "wasm32"), feature = "stories"))]
mod activity_story;
#[cfg(all(not(target_arch = "wasm32"), feature = "stories"))]
rune_register::register!(crate::stories::STORY_LIST: crate::stories::Story = [
    crate::stories::Story::session("Timeline/Local agent activity", activity_story::KEYS)
        .variants(activity_story::VARIANTS),
]);
pub(crate) mod usage;
pub use connection::shutdown;
pub(crate) use connection::checkout_snapshot_once;

use opencode_kernel::{Feature, KernelBuilder, Slot};
use rune::Tx;
use serde_json::{Value, json};
use std::collections::HashMap;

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

use connection::{Link, LinkEffect, LinkEvent};

#[derive(Default)]
struct State {
    link: Link,
    references: references::Preparation,
    saved_reviews: saved_review::SavedReviews,
    proposals: plan::Proposals,
    usage_session: Option<(String, &'static str)>,
    invocations: invocations::Catalog,
    drafts: HashMap<String, Harness>,
    /// Approval questions are addressed to the specific provider request that issued them.
    replays: HashMap<String, history::Replay>,
    catch_up: history::CatchUp,
    cursor: i64,
    submitting: HashMap<String, starting::Submission>,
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
        turn_review::register(b);
        integrations::register(b);
        b.register_slot(&queue::QUEUES);
        b.register_slot(&queue::NOTICE);
        b.register_slot(&checkout_tabs::LINK);
        b.register_slot(&watch_activity::ACTIVITY);
        b.register_slot(&crate::session::inbox::branches::requests::WATCHES);
        b.register_slot(&usage::WINDOWS);
        b.schedule(crate::tick::stage::INGEST_STREAM, "local_agents.poll", poll);
        b.schedule(crate::tick::stage::INGEST_STREAM, "local_agents.queue_notice", queue::poll_notice).after("local_agents.poll");
        b.schedule(crate::tick::stage::INGEST_STREAM, "watch_activity.poll", watch_activity::poll).after("local_agents.poll");
        b.schedule(crate::tick::stage::INGEST_STREAM, "local_checkouts.poll", checkout_tabs::poll).after("watch_activity.poll");
    }
}

pub use ownership::managed;
pub(crate) use ownership::{load_ownership, ownership_ready, panel_owner};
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

pub(crate) fn fixture_journal(id: &str) {
    ownership::record(id);
}

pub(crate) fn owns_or_fixture(s: &App, id: &str) -> bool {
    queue::owns_panel(s, id) || (matches!(*s.source, Source::Fixture) && managed(id))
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

pub(crate) use options::{clear_opencode_seed, opencode_draft_model, forget_draft_pick, mode, model, opening, pick, remember_opencode, restore_draft_pick, seed_draft_pick, rows, variants};

fn command(s: &mut App, cmd: Value) -> Result<(), String> {
    command_with_payload(s, cmd, None)
}

fn command_with_payload(s: &mut App, cmd: Value, payload: Option<attachments::Payload>) -> Result<(), String> {
    ensure_connection(s)?;
    let Link::Online(c) = &s.kernel.slots.get(&STATE).link else {
        unreachable!()
    };
    c.send(cmd, payload)
}

fn ensure_connection(s: &mut App) -> Result<(), String> {
    if !local(s) {
        return Err("Local agents require a writable local desktop session.".into());
    }
    if matches!(s.kernel.slots.get(&STATE).link, Link::Online(_)) {
        return Ok(());
    }
    match connection::start((*s.waker).clone(), s.kernel.slots.get(&STATE).cursor) {
        Ok(c) => {
            s.kernel.slots.get_mut(&STATE).link.step(LinkEvent::Connected(c));
            history::resume(s);
            Ok(())
        }
        Err(e) => {
            s.kernel.slots.get_mut(&STATE).link.step(LinkEvent::Retry(*s.clock + 5.0));
            Err(e)
        }
    }
}

pub fn stop(s: &mut App, id: &str) -> bool {
    if !owns(s, id) { return false; }
    if let Err(e) = command(s, json!({"id":"stop","op":"stop","session":id})) {
        crate::status_toast::fail(s, "Stop failed", e);
    }
    true
}

pub(crate) fn promoting_draft(s: &App) -> bool {
    matches!(&*s.route, Route::Draft(id) if s.kernel.slots.get(&STATE).submitting.contains_key(id))
}

pub(crate) fn supports_direct_shell(s: &App) -> bool {
    match &*s.route {
        Route::Session { id, .. } => !owns_or_fixture(s, id),
        Route::Draft(_) => picker_scope(s).is_none_or(|(h, _, _)| h == Harness::OpenCode),
        _ => false,
    }
}

pub fn submit(s: &mut App, _tx: &mut Tx) -> bool {
    if let Some(title) = starting::status(s) {
        crate::status_toast::say(s, title, "Send your follow-up once the session opens.");
        return true;
    }
    if !picker_scope(s).is_some_and(|(h, _, _)| h != Harness::OpenCode)
        && s.composer.pills().any(|(_, id)| id.starts_with("invoke:"))
    {
        crate::status_toast::fail(s, "Send failed", "Remove the native command or skill, or switch back to its harness.");
        return true;
    }
    submit_input(s, None)
}

pub(crate) fn send_comment(s: &mut App, key: u64) -> Option<String> {
    let scope = s.active_session_id()?.to_owned();
    if s.kernel.slots.get(&STATE).submitting.contains_key(&scope) { return None; }
    submit_input(s, Some(key));
    s.kernel.slots.get(&STATE).submitting.get(&scope).map(|p| p.draft.message.clone())
}

fn submit_input(s: &mut App, only: Option<u64>) -> bool {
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
            (opencode_kit::client::session_id(), Some(h))
        }
        Route::Session { id, .. } if subagents::projected(id) => return true,
        Route::Session { id, .. } if managed(id) => (id.clone(), None),
        _ => return false,
    };
    // Match packages/desktop/apps/desktop/src/session/inbox/send.rs.
    // A new session still owns uploads under its draft key.
    if only.is_none() && s.composer_ext.attach.has_pending_uploads_for(
        crate::servers::runtime::active(s), crate::restore::draft_key_ref(&s.route),
    ) {
        crate::status_toast::say(s, opencode_i18n::t!("rune.send.uploading.title"), opencode_i18n::t!("rune.send.uploading.description"));
        return true;
    }
    let mut draft = attachments::Draft::capture(s, only);
    if draft.entry.text.trim().is_empty() && !draft.has_extras() { return true; }
    let message = opencode_kit::client::message_id();
    draft.message = message.clone();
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
    let state = s.kernel.slots.get(&STATE);
    if state.catch_up.reading(&scope) || state.replays.contains_key(&scope) {
        crate::status_toast::say(s, "Chat history is loading", "Send once the session history is available.");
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
    let mut request = json!({"op":"send","queueIfBusy":true,"id":{"submit":scope,"message":message,"session":session},
        "session":session,"boundary":s.session(&session).and_then(|i| i.revert()),"message":message,"text":draft.entry.text,"model":options["model"],"reasoning":options["reasoning"],
        "access":crate::pickers::access::selected(s),"plan":mode(s) == Some("plan")});
    if let Some((Harness::OpenCode, _, false)) = picker_scope(s)
        && let Some(pick) = s.composer_ext.pickers.selections.get(&scope)
    {
        let model = s.composer_ext.pickers.resolve_selection(pick.clone()).model;
        if !model.provider.is_empty() && !model.id.is_empty() {
            request["model"] = json!(format!("{}/{}", model.provider, model.id));
            request["reasoning"] = json!(Some(model.variant).filter(|variant| !variant.is_empty()));
        }
    }
    match only.map_or_else(|| invocations::encoded(s), |_| Ok(None)) {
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
        if worktree && let Some(project) = s.draft_project() {
            request["projectID"] = json!(project.id);
            if let Some(opencode_kit::client::worktrees::Branch::Local(target)) = crate::new_worktree::start_branch(s) {
                request["target"] = json!(target);
            }
        }
        request["base"] = json!(base);
    }
    let Some(payload) = attachments::Payload::new(s, draft.clone()) else { return true };
    if let Err(e) = command_with_payload(s, request, Some(payload)) {
        crate::status_toast::fail(s, "Send failed", e);
    } else {
        let pending = starting::Submission::begin(s, draft, worktree);
        s.kernel.slots.get_mut(&STATE).submitting.insert(scope, pending);
    }
    true
}

fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    // A window has one retry deadline per link, like the branch retry in
    // packages/desktop/apps/desktop/src/session/inbox/branches.rs.
    const RETRY: rune::WakeKey = rune::WakeKey::new(u64::from_be_bytes(*b"ag-link0"));
    if !local(s) {
        return review_findings::poll(s, tx);
    }
    let catalog_changed = catalog::sync(s) | capabilities::poll(s) | usage::poll(s, tx);
    match s.kernel.slots.get(&STATE).link.poll(now) {
        LinkEffect::Probe if connection::database().is_some_and(|p| p.is_file()) => {
            // Foreground commands report startup errors. Background discovery retries quietly.
            if ensure_connection(s).is_err() { tx.wake_at_key(RETRY, now + 5.0); }
        }
        LinkEffect::Probe => {
            s.kernel.slots.get_mut(&STATE).link.step(LinkEvent::Retry(now + 5.0));
            tx.wake_at_key(RETRY, now + 5.0);
        }
        LinkEffect::Wait(at) => tx.wake_at_key(RETRY, at),
        LinkEffect::None => {}
    }
    let Link::Online(c) = &s.kernel.slots.get(&STATE).link else {
        return catalog_changed;
    };
    let mut updates = Vec::new();
    for update in c.events.try_iter().take(512) {
        let snapshot = update["replayEnds"].is_object();
        updates.push(update);
        // Give the sidebar a frame before applying potentially expensive transcript batches.
        if snapshot { break; }
    }
    let mut changed = catalog_changed || !updates.is_empty();
    if updates.len() == 512 || updates.last().is_some_and(|update| update["replayEnds"].is_object()) {
        tx.wake_after(std::time::Duration::ZERO);
    }
    let server = crate::servers::runtime::active(s).clone();
    let mut removed = Vec::new();
    for mut update in updates {
        if turn_review::receive(s, &mut update) { continue; }
        if let Some(rows) = update.get_mut("sidebarChildren").and_then(Value::as_array_mut) {
            sidebar::restore_children(s, rows);
            continue;
        }
        if let Some(ends) = update["replayEnds"].as_object() {
            if let Ok(snapshot) = serde::Deserialize::deserialize(&update["ownership"]) {
                ownership::receive(snapshot);
            }
            // packages/app/src/shell/titlebar/sidebar-view.ts groups children from session
            // metadata. Restore those rows before the first transcript replay batch.
            if let Some(rows) = update["sidebarRows"].as_array() {
                sidebar::restore(s, rows, ends);
            }
            s.kernel.slots.get_mut(&STATE).catch_up.step(history::JournalEvent::Connected(ends));
            continue;
        }
        if let Some(id) = update["id"]["rewind"].as_str() {
            let result = update["error"].as_str().map_or(Ok(()), |e| Err(opencode_kit::wire_error::WireError::new("rewind", id, opencode_kit::wire_error::WireKind::Shape(e.into()))));
            opencode_feature_history::rewind::revert_settled(s, id, update["id"]["attempt"].as_u64().unwrap_or_default() as u32, result);
            continue;
        }
        if routing::fork_reply(s, &update, tx) { continue; }
        if queue::receive(s, &update) { continue; }
        if saved_review::receive(s, &update, tx) || plan::receive(s, &update, tx) { continue; }
        if invocations::received(s, &update, tx) { continue; }
        if let Some(id) = update["id"]["rename"].as_str() {
            let error = update["error"].as_str().map(|message| opencode_kit::wire_error::WireError::new("PATCH", id,
                opencode_kit::wire_error::WireKind::Shape(message.into())));
            s.session_write_replied(&json!({"kind":"rename","sessionID":id,"title":update["id"]["title"],"ok":error.is_none()}), error, tx);
            continue;
        }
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
            let Some(message) = update["id"]["message"].as_str() else { continue };
            if s.kernel.slots.get(&STATE).submitting.get(scope).is_none_or(|p| p.draft.message != message) { continue; }
            if update["workspaceReady"] == true {
                if let Some(p) = s.kernel.slots.get_mut(&STATE).submitting.get_mut(scope) { p.ready(); }
                continue;
            }
            let pending = s.kernel.slots.get_mut(&STATE).submitting.remove(scope);
            let accepted = update["error"].is_null();
            use opencode_runtime::SendResult;
            let result = if accepted { SendResult::Accepted } else { SendResult::Failed };
            // Draft::accepted removes equal attachments. A selection has no card to consume.
            if crate::quote::selection::receipt(s, scope, message, result) {
                if let Some(error) = update["error"].as_str() {
                    crate::status_toast::fail(s, "Send failed", error);
                }
                continue;
            }
            crate::quote::send_result(s, message, result);
            if let Some(error) = update["error"].as_str() {
                if let Some(pending) = pending {
                    if let Some(session) = update["id"]["session"].as_str() { pending.draft.failed(session); }
                    pending.finish(s, scope, starting::Event::Failed);
                }
                crate::status_toast::fail(s, "Send failed", error);
            } else if let Some(pending) = pending {
                pending.finish(s, scope, starting::Event::Accepted);
                if update["result"]["queued"] == true {
                    queue::acknowledge(s, scope);
                }
                let shown = matches!(&*s.route, Route::Draft(id) | Route::Session { id, .. } if id == scope);
                if shown {
                    s.suggest(crate::suggestions::machine::Event::Close, tx);
                }
                if let Some(id) = update["result"]["session"].as_str().filter(|id| *id != scope) {
                    ownership::record(id);
                    if let Some(h) = s.kernel.slots.get(&STATE).drafts.get(scope).copied() {
                        crate::pickers::access::promote(s, h.id(), scope, id);
                    }
                    forget_draft_pick(s, scope);
                    if shown { s.park_shown_draft(); }
                    let server = opencode_kit::servers::ServerKey::sidecar();
                    s.composer_ext.attach.promote_uploads(&server, scope, id);
                    crate::restore::Restore::promote_session_draft(s, &server, scope, id);
                    let directory = update["result"]["cwd"].as_str().unwrap_or_default();
                    if let Some(project) = update["id"]["worktreeProject"].as_str()
                        && !directory.is_empty()
                        && !opencode_kit::project::project_has_sandbox(project, directory)
                    {
                        opencode_kit::model::add_project_sandbox(project, directory.to_owned());
                        s.worktree_updated(project);
                    }
                    s.promote_draft_tab(scope, id, directory);
                    if shown { s.open_now(id, tx); }
                }
            }
            continue;
        }
        if update["disconnected"] == true {
            s.kernel.slots.get_mut(&STATE).invocations.disconnect();
            for (scope, pending) in std::mem::take(&mut s.kernel.slots.get_mut(&STATE).submitting) {
                let draft = &pending.draft;
                if crate::quote::selection::receipt(s, &scope, &draft.message, opencode_runtime::SendResult::Failed) { continue; }
                crate::quote::send_result(s, &draft.message, opencode_runtime::SendResult::Failed);
                pending.finish(s, &scope, starting::Event::Failed);
            }
            s.kernel.slots.get_mut(&STATE).link.step(LinkEvent::Retry(now + 1.0));
            tx.wake_at_key(RETRY, now + 1.0);
        } else if let Some(error) = update["error"].as_str() {
            crate::status_toast::fail(s, "Agent engine", error);
        } else if update["session"].is_string() {
            let seq = update["seq"].as_i64().unwrap_or_default();
            if seq <= s.kernel.slots.get(&STATE).cursor {
                continue;
            }
            s.kernel.slots.get_mut(&STATE).cursor = seq;
            let rows = s.kernel.slots.get_mut(&STATE).catch_up.step(history::JournalEvent::Row(update));
            for row in rows {
                journal_row(s, &row, &mut removed, tx);
            }
        }
    }
    if !removed.is_empty() {
        use crate::session_menu::SessionMenuHost;
        // packages/desktop/apps/desktop/src/session/menu/delete_tabs.rs can navigate
        // and save tabs. Finish applying this server's events before doing either.
        s.on_sessions_removed(&server, &removed, tx);
    }
    changed |= review_findings::poll(s, tx);
    changed
}

fn journal_row(s: &mut App, update: &Value, removed: &mut Vec<String>, tx: &mut Tx) {
    let Some(id) = update["session"].as_str() else { return };
    let event = &update["event"];
    plan::journal(s, id, update, tx);
    let at = update["at"]
        .as_i64()
        .filter(|v| *v > 0)
        .unwrap_or(*s.now_ms);
    if event["type"]=="deleted" {
        let start = removed.len();
        removed.push(id.to_owned());
        subagents::collect_projected(s, id, removed);
        let gone = &removed[start..];
        // Match packages/desktop/apps/desktop/src/session/events/incoming/deleted.rs
        // for bulk membership, but only collect this journal's projected children.
        let index = (gone.len() > 8).then(|| gone.iter().map(String::as_str).collect::<std::collections::HashSet<_>>());
        s.sessions.retain(|info| match &index {
            Some(ids) => !ids.contains(info.id.as_str()),
            None => !gone.iter().any(|id| id == info.id.as_str()),
        });
        for removed in gone {
            s.transcript_edits.remove(&mut s.transcripts, removed);
            s.running.remove(removed);
        }
        s.kernel.slots.get_mut(&STATE).replays.remove(id);
    } else if event["type"] == "titleChanged" {
        // packages/app/src/shell/titlebar/session-rename-dialog-machine.ts confirms the
        // editor with the write reply. The journal broadcasts the new title to every window.
        s.apply_event("session.renamed", &json!({"sessionID":id,"title":event["title"]}));
        let here = crate::servers::runtime::active(s).clone();
        if let Some(info) = s.sidebar_inbox.archives.get_mut(&here).and_then(|a| a.list.iter_mut().find(|i| i.id == id))
            && let Some(title) = event["title"].as_str()
        {
            info.title = title.into();
        }
        s.note_tab_titles();
    } else if event["type"]=="archiveChanged" {
        if event["archived"]==true {
            if let Some(i) = s.session_index(id) {
                s.write_session_meta_at(i, |info| info.set_archived(opencode_kit::model::OptTimestamp::some(at)));
                s.inbox_file(s.sessions[i].clone());
            }
        } else {s.unarchive_session_locally(id);}
    } else if event["type"] == "created" {
        ownership::record(id);
        let info = sidebar::created(s, id, event, at);
        // packages/app/src/session/model.ts resolves the project from
        // the session directory when project metadata arrives later.
        if let Some(i) = s.session_index(id) {
            sidebar::merge_created(&mut s.sessions[i], info);
        } else {
            s.sessions.insert(0, info);
        }
    } else {
        history::live(s, id, update);
        if event["type"] == "done" { usage::completed(s, tx, id); }
    }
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
