//! packages/desktop/plugins/terminal/init.js drops unlisted PTYs. On relaunch that
//! also discards open tabs if the local service lost its shells. Keep the saved
//! strip in Call::Listing until missing shells have new IDs, then publish it once.

use opencode_kit::persistent_pty::{PersistentPtyInfo, TerminalCreate};

use super::{App, Server, TerminalJob, TerminalSurfaceHost, calls, panel_key, persist};
use crate::{panels, servers};

struct Tab {
    id: String,
    custom_title: Option<String>,
    number: usize,
    size: Option<(u16, u16)>,
}

pub(super) fn list(app: &mut App, ws: &str, session: &str, saved: &persist::StoredWorkspace) -> bool {
    if !app.persists()
        || !app.allows_terminal_input()
        || !servers::runtime::active(app).is_sidecar()
        || !servers::sidecar::managed()
    {
        return false;
    }
    let Some(server) = app.live_server_ref().filter(|s| s.is_local()) else {
        return false;
    };
    let Some(dir) = app.session_directory(session).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some(side) = app.kernel.slots.untracked(&panels::SIDE).sessions.get(session) else {
        return false;
    };
    // Only the open strip owns tabs. The workspace cache can also contain
    // other clients' PTYs and the closed stack can contain old instances.
    let strip = &side.tab_state.tabs;
    let open: Vec<_> = strip
        .all
        .iter()
        .filter_map(|key| key.strip_prefix("terminal:"))
        .filter(|id| id.starts_with("pty_"))
        .enumerate()
        .map(|(index, id)| {
            let item = saved.all.iter().find(|t| t.id == id);
            let number = item.map_or(0, |t| t.title_number);
            Tab {
                id: id.to_owned(),
                number: if number == 0 { index + 1 } else { number },
                custom_title: item.filter(|t| t.custom_title).map(|t| t.title.clone()),
                size: item.and_then(|t| t.cols.zip(t.rows)),
            }
        })
        .collect();
    if open.is_empty() {
        return false;
    }
    let mut active = strip
        .active
        .as_deref()
        .and_then(|k| k.strip_prefix("terminal:"))
        .map(str::to_owned)
        .or_else(|| saved.active.clone());
    let launch = calls::launch_inputs(app, server);
    let (ws, session, dir) = (ws.to_owned(), session.to_owned(), dir.to_owned());
    app.job_async(move |srv| async move {
        let mut order: Vec<_> = open.iter().map(|t| t.id.clone()).collect();
        let mut replacements = Vec::new();
        let mut failure = None;
        let mut result = srv.terminal_list(&session).await.map_err(|e| e.to_string());
        // A failed listing says nothing about which shells survived. Never
        // replay a command, or restart a PTY the server explicitly lists as exited.
        if let Ok(list) = &mut result {
            for (slot, tab) in order.iter_mut().zip(open) {
                if list.iter().any(|info| info.id == tab.id) {
                    continue;
                }
                match start(&srv, &launch, &session, &dir, &tab).await {
                    Ok(info) => {
                        if active.as_ref() == Some(&tab.id) {
                            active = Some(info.id.clone());
                        }
                        slot.clone_from(&info.id);
                        replacements.push((tab.id, info.id.clone()));
                        list.push(info);
                    }
                    Err(error) => failure = Some(error),
                }
            }
        }
        Box::new(move |app: &mut App, tx: &mut rune::Tx| {
            if let Some(error) = failure {
                if result.as_ref().is_ok_and(|list| list.is_empty()) {
                    result = Err(error);
                } else {
                    crate::status_toast::fail(app, opencode_i18n::t!("plugin.terminal.create.failed"), error);
                }
            }
            for (old, new) in &replacements {
                if !replace(app, &session, old, new) {
                    // The tab closed while the server was starting its shell.
                    app.spawn_job(TerminalJob::Remove { pty_id: new.clone() });
                    if let Ok(list) = &mut result {
                        list.retain(|info| info.id != *new);
                    }
                }
            }
            calls::listed(app, &ws, &order, active, result, tx);
            if !replacements.is_empty() {
                app.queue_terminal_save();
            }
        }) as crate::jobs::Apply
    });
    true
}

async fn start(
    srv: &Server,
    launch: &calls::Launch,
    session: &str,
    dir: &str,
    tab: &Tab,
) -> Result<PersistentPtyInfo, String> {
    let title = tab
        .custom_title
        .clone()
        .unwrap_or_else(|| format!("Terminal {}", tab.number));
    let input = TerminalCreate::new(title).cwd(Some(dir.to_owned())).size(tab.size);
    let (input, _) = calls::launch(srv, launch, input, None, Vec::new()).await;
    let info = srv.terminal_create(session, &input).await.map_err(|e| e.to_string())?;
    // Only userTitle survives a shell's first OSC title update.
    if let Some(title) = &tab.custom_title
        && let Ok(renamed) = srv.terminal_rename(&info.id, Some(title)).await
    {
        return Ok(renamed);
    }
    Ok(info)
}

fn replace(app: &mut App, session: &str, old: &str, new: &str) -> bool {
    let Some(side) = app.kernel.slots.get_mut(&panels::SIDE).sessions.get_mut(session) else {
        return false;
    };
    let state = &mut side.tab_state;
    let tabs = &mut state.tabs;
    let (old, new) = (panel_key(old), panel_key(new));
    let Some(slot) = tabs.all.iter_mut().find(|k| **k == old) else {
        return false;
    };
    slot.clone_from(&new);
    if let Some(pane) = tabs.panes.remove(&old) {
        tabs.panes.insert(new.clone(), pane);
    }
    for key in tabs
        .active
        .iter_mut()
        .chain(tabs.selected.values_mut())
        .chain(state.preview.iter_mut())
    {
        if *key == old {
            key.clone_from(&new);
        }
    }
    true
}
