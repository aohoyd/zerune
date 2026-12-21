//! Apply journal metadata before transcript replay starts.
use std::collections::{HashMap, HashSet};

use opencode_kit::model::{OptTimestamp, SessionInfo};
use serde_json::Value;

use crate::App;

// packages/desktop/apps/desktop/src/shell/navigation/subagents.rs refreshes
// children on expansion. Editable chats live in the local journal even when
// the server's read-only subagents are hidden.
pub(crate) fn request_children(s: &mut App, parent: &str) {
    if super::owns(s, parent) && !super::subagents::projected(parent)
        && let Err(error) = super::command(s, serde_json::json!({"op":"sidebarChildren","parent":parent}))
    {
        crate::status_toast::fail(s, "Could not load child chats", error);
    }
}

pub(super) fn restore_children(s: &mut App, rows: &mut Vec<Value>) {
    // Another window may already have applied newer changes to a shared row.
    // Fill gaps only, leaving live titles, activity and archive state untouched.
    rows.retain(|row| {
        let Some(id) = row["session"].as_str() else { return false };
        let existing = s.session_untracked(id);
        if row["event"]["type"] == "created" {
            super::ownership::record(id);
            // A restored tab can have a title before it has its journal parent.
            return existing.is_none_or(|info| info.parent.as_deref() != row["event"]["parent"].as_str());
        }
        existing.is_none()
    });
    restore(s, rows, &serde_json::Map::new());
}

pub(super) fn created(s: &mut App, id: &str, event: &Value, at: i64) -> SessionInfo {
    let mut info = SessionInfo {
        id: id.into(),
        directory: event["cwd"].as_str().unwrap_or_default().into(),
        title: event["harness"].as_str().unwrap_or_default().into(),
        agent: opencode_kit::model::intern_agent_opt(event["harness"].as_str().unwrap_or_default()),
        parent: opencode_kit::model::intern_parent_opt(event["parent"].as_str()),
        created: at,
        updated: at,
        ..Default::default()
    };
    if let Some(source) = event["sourceCheckout"].as_str()
        && let Some(project) = s.project_for_session_in(&info, source).map(|p| p.id.clone())
        && !opencode_kit::project::project_has_sandbox(&project, &info.directory)
    {
        opencode_kit::model::add_project_sandbox(&project, info.directory.clone());
        s.worktree_updated(&project);
    }
    info.project = s
        .project_for_session(&info)
        .map(|p| opencode_kit::model::intern_project(&p.id))
        .unwrap_or_default();
    info
}

pub(super) fn merge_created(old: &mut SessionInfo, info: SessionInfo) {
    old.directory = info.directory;
    old.agent = info.agent;
    old.parent = info.parent;
    if !info.project.is_empty() { old.project = info.project; }
}

pub(super) fn restore(s: &mut App, rows: &[Value], ends: &serde_json::Map<String, Value>) {
    if rows.is_empty() { return; }
    let here = crate::servers::runtime::active(s).clone();
    let mut positions: HashMap<_, _> = s.sessions.iter().enumerate().map(|(i, row)| (row.id.clone(), i)).collect();
    let original_len = s.sessions.len();
    let mut archive_changes = HashSet::new();
    let mut archived = Vec::new();
    let mut renamed = false;
    let mut unarchived = false;
    for row in rows {
        let Some(id) = row["session"].as_str() else { continue };
        let event = &row["event"];
        let at = row["at"].as_i64().filter(|at| *at > 0).unwrap_or(*s.now_ms);
        let position = positions.get(id).copied();
        match event["type"].as_str() {
            Some("created") => {
                let info = created(s, id, event, at);
                if let Some(i) = position {
                    merge_created(&mut s.sessions[i], info);
                } else {
                    positions.insert(info.id.clone(), s.sessions.len());
                    s.push_session(info);
                }
            }
            Some("rewind") => {
                if let Some(i) = position {
                    s.write_session_meta_at(i, |info| info.set_revert(event["boundary"].as_str().map(str::to_owned)));
                }
            }
            Some("sessionStarted") => super::native_sessions::observe(s, id, event),
            Some("titleChanged") => {
                if let (Some(i), Some(title)) = (position, event["title"].as_str()) {
                    s.write_session_meta_at(i, |info| info.title = title.into());
                    s.rename_home_project_session(&here, id, title);
                    renamed = true;
                }
            }
            Some("archiveChanged") => {
                if let Some(i) = position {
                    archive_changes.insert(id);
                    if event["archived"] == true {
                        s.write_session_meta_at(i, |info| info.set_archived(OptTimestamp::some(at)));
                        if s.sessions[i].parent.is_none() { archived.push(i); }
                    } else {
                        s.write_session_meta_at(i, |info| info.set_archived(OptTimestamp::NONE));
                        unarchived = true;
                    }
                }
            }
            // Activity and running state share the server checkout. Replay skips transcript
            // rows a sibling window already applied, so keep its newer activity as well.
            Some("sidebarBusy" | "sidebarIdle") if position.is_some_and(|i| i < original_len)
                && ends.get(id).and_then(Value::as_i64)
                    .is_some_and(|through| super::history::applied_after(s, id, through)) => {}
            Some("sidebarBusy") => {
                if let Some(i) = position {
                    s.write_session_meta_at(i, |info| {
                        info.updated = at;
                        info.busy = OptTimestamp::some(at);
                        info.set_outcome(None);
                    });
                    s.running.insert(id.into());
                }
            }
            Some("sidebarIdle") => {
                if let Some(i) = position {
                    s.write_session_meta_at(i, |info| {
                        info.updated = at;
                        info.idle = OptTimestamp::some(at);
                        let failed = event["failed"].as_i64() == Some(1);
                        info.set_outcome(Some(super::timeline::outcome(event["status"].as_str(), failed)));
                    });
                    s.running.remove(id);
                }
            }
            _ => {}
        }
    }
    if !archive_changes.is_empty() {
        let hidden: Vec<_> = archived.iter().map(|&i| s.sessions[i].id.to_string()).collect();
        s.hide_home_project_sessions(&here, &hidden);
        let filed: Vec<_> = archived.into_iter().rev().map(|i| s.sessions[i].clone()).collect();
        let archive = &mut s.sidebar_inbox.archives.entry(here.clone()).or_default().list;
        archive.retain(|info| !archive_changes.contains(info.id.as_str()));
        archive.splice(..0, filed);
    }
    if unarchived { s.invalidate_home_project_sessions(&here); }
    // Preserve the live insert-at-front order with a single move of the previous list.
    let added = s.sessions.len() - original_len;
    if added > 0 {
        s.sessions[original_len..].reverse();
        s.sessions.rotate_right(added);
    }
    if renamed { s.session_search.invalidate(); }
    s.note_tab_titles();
}
