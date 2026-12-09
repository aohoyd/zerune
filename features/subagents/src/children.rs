use std::collections::HashMap;
use rune::Icon;

use crate::{Running, SubagentsHost, running_subagents};

static ROBOT: Icon = Icon {
    name: "subagent-robot",
    view: 16.0,
    body: r#"<rect x="2" y="5" width="12" height="9" rx="2" stroke="currentColor"/><path d="M8 5V2m-3 7h1m4 0h1" stroke="currentColor" stroke-linecap="round"/>"#,
};

pub fn child_icon(editable: bool) -> &'static Icon {
    if editable { &rune_theme_opencode::icons::PROMPT } else { &ROBOT }
}

/// Direct, unarchived children with a running session/job or an unanswered request.
pub fn active_children(host: &dyn SubagentsHost, parent: &str) -> Vec<Running> {
    let mut live: HashMap<_, _> = running_subagents(host, parent).into_iter()
        .map(|row| (row.session.clone(), row)).collect();
    let mut rows = Vec::new();
    for child in host.sessions().iter().filter(|i| host.activity_parent(&i.id) == Some(parent) && host.visible_child(&i.id) && i.archived().is_none()) {
        let waiting = host.needs_input(&child.id);
        let row = match live.remove(child.id.as_str()) {
            Some(row) => row,
            None if waiting => Running {
                session: child.id.to_string(), label: child.title.to_string(), agent: child.agent.to_string(),
                started: host.run_started(&child.id, None),
            },
            None => continue,
        };
        rows.push((!waiting, row));
    }
    rows.sort_unstable_by(|(a, x), (b, y)| (a, x.started, &x.session).cmp(&(b, y.started, &y.session)));
    rows.into_iter().map(|(_, row)| row).collect()
}
