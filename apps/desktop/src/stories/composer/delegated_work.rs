use crate::{App, stories::sid};
use opencode_kit::model::SessionInfo;

/// Three native agents and three delegated chats, one long run of each kind.
fn mixed_work(s: &mut App) {
    crate::scenes::open_scene(s);
    s.finish_stream();
    let parent = sid(s);
    let from = s.session(&parent).cloned().unwrap_or_default();
    s.sessions.retain(|info| info.parent.as_deref() != Some(&parent));
    for (i, title) in ["Long subchat", "Long agent", "Quick subchat", "Quick agent", "Interrupted subchat", "Failed agent"].into_iter().enumerate() {
        let id = format!("ses_activity_child_{i}");
        #[cfg(not(target_arch = "wasm32"))]
        if i % 2 == 0 { crate::session::agents::fixture_journal(&id); }
        let started = *s.now_ms - 60_000;
        let idle = (i >= 2).then_some(started + 10_000 * i as i64);
        s.sessions.push(SessionInfo { id: id.as_str().into(), title: title.into(), parent: opencode_kit::model::intern_parent(&parent),
            project: from.project.clone(), directory: from.directory.share(), created: started, busy: opencode_kit::model::OptTimestamp::some(started),
            updated: idle.unwrap_or(started), idle: opencode_kit::model::OptTimestamp::from_option(idle), outcome: opencode_kit::model::SessionOutcome::parse(idle.map(|_| match i { 4 => "interrupted", 5 => "failed", _ => "succeeded" })).0,
            ..Default::default() });
        let transcript = opencode_kit::model::Transcript::new(id.clone(), vec![
            opencode_kit::model::Message::User { id: format!("activity-prompt-{i}"), text: title.into() }
        ]);
        s.transcripts.insert(id.clone(), transcript);
        if i < 2 { s.running.insert(id); }
    }
    crate::subagents::shells::set_open(s, true);
}

rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("project-subchat-archive", |s| {
        mixed_work(s);
        crate::scenes::side_tabs(s);
        s.settings.new_navigation.mode = crate::settings::new_navigation::NavMode::Projects;
        s.settings.new_navigation.subagents = true;
        *s.route = crate::Route::here("ses_activity_child_2".into());
        let at = opencode_kit::model::OptTimestamp::some(*s.now_ms - 5_000);
        if let Some(chat) = s.sessions.iter_mut().find(|info| info.id == "ses_activity_child_4") {
            chat.set_archived(at);
        }
        crate::shell::navigation::state_mut(s).collapsed.insert("project-archive".into());
    }),
    ("nested-work", |s| {
        mixed_work(s);
        let owner = "ses_activity_child_0";
        for id in ["ses_activity_child_1", "ses_activity_child_2"] {
            if let Some(info) = s.sessions.iter_mut().find(|info| info.id == id) {
                info.parent = opencode_kit::model::intern_parent(&owner);
            }
        }
        *s.route = crate::Route::here(owner.into());
    }),
    ("mixed-work", mixed_work),
    ("finished-work", |s| {
        mixed_work(s);
        for id in ["ses_activity_child_0", "ses_activity_child_1"] {
            s.running.remove(id);
            if let Some(info) = s.sessions.iter_mut().find(|info| info.id == id) {
                info.idle = opencode_kit::model::OptTimestamp::some(*s.now_ms);
                info.updated = *s.now_ms;
                info.set_outcome(Some("succeeded"));
            }
        }
        crate::subagents::shells::set_open(s, false);
    }),
    ("mixed-work-shell", |s| {
        mixed_work(s);
        let session = sid(s);
        let directory = s.session(&session).map(|i| i.directory.clone()).unwrap_or_default();
        s.kernel.slots.get_mut(&crate::subagents::SHELLS).push_running(crate::subagents::Shell {
            id: "activity-shell".into(), call: String::new(), session, command: "vite dev".into(),
            directory, started: *s.now_ms - 60_000,
        });
        if let Some(info) = s.sessions.iter_mut().find(|info| info.id == "ses_activity_child_2") {
            info.idle = opencode_kit::model::OptTimestamp::NONE;
            info.set_outcome(None);
        }
        s.add_pending(opencode_kit::model::Pending::Permission {
            automation: None, id: "activity-permission".into(), session: "ses_activity_child_2".into(), action: "bash".into(),
            resources: vec![], message: "Run cargo check?".into(), input: None, can_save: false, required: true,
        });
    }),
]);
