//! Extra grouping rules applied before upstream computes line geometry and keyboard order.
use super::super::{model::*, view_model::Zone};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Footer {
    More(usize),
    Less,
    Archive,
}

pub(crate) fn branch(saved: Option<SubagentView>, reveal: bool) -> SubagentView {
    match saved {
        Some(SubagentView::All) => SubagentView::All,
        _ if reveal => SubagentView::All,
        _ => SubagentView::FoldedAll,
    }
}

pub(crate) fn exclude_archived(input: &ViewInput, zones: &mut [Option<Zone>]) {
    for (s, z) in input.sessions.iter().zip(zones) {
        if s.archived {
            *z = None;
        }
    }
}

fn section(id: String, heading: SectionHeading, collapsed: bool) -> Section {
    Section {
        vhdr_key: format!("nav-vhdr-{id}"),
        id,
        kind: SectionKind::Group,
        heading: Some(heading),
        collapsible: true,
        collapsed,
        rows: Vec::new(),
        hidden_mark: None,
        hidden_sessions: Rc::from([]),
        unread: Rc::from([]),
        read: Rc::from([]),
        running: 0,
        footer: None,
    }
}

fn archive(input: &ViewInput) -> Section {
    let mut sec = section(
        "project-archive".into(),
        SectionHeading::Archive,
        !input.collapsed.contains("project-archive"),
    );
    let archived = input.sessions.iter().filter(|s| s.archived && s.kind.owns_archive());
    if sec.collapsed {
        sec.hidden_sessions = archived.map(|s| (s.server.clone(), s.id.clone())).collect();
    } else {
        let mut items: Vec<_> = archived.collect();
        items.sort_unstable_by(|a, b| b.activity.cmp(&a.activity).then_with(|| a.key.cmp(&b.key)));
        sec.rows = items
            .into_iter()
            .map(|session| {
                Row::Session(SessionRow {
                    session: Rc::clone(session),
                    status: Status::Idle,
                    depth: 0,
                    guides: 0,
                    subagents: None,
                    pinned: false,
                    archived: true,
                    hidden_until_reply: false,
                    more: Vec::new(),
                    epoch: 0,
                })
            })
            .collect();
        sec.footer = Some(Footer::Archive);
    }
    sec
}

pub(crate) fn page_key(id: &str) -> String {
    format!("show-all:{id}")
}

const PREVIEW_ROOTS: usize = 5;

/// The last overflow row can be visible solely because it is selected.
/// In that case there is no More footer to invalidate the selection shortcut.
pub(in super::super) fn selection_can_repage(section: &Section, position: usize) -> bool {
    matches!(section.heading, Some(SectionHeading::Project { .. }))
        && position >= PREVIEW_ROOTS
        && section.rows[..position]
            .iter()
            .filter(|r| matches!(r, Row::Session(sr) if sr.depth == 0))
            .nth(PREVIEW_ROOTS - 1)
            .is_some()
}

fn page(sec: &mut Section, input: &ViewInput) {
    let all = input.collapsed.contains(&page_key(&sec.id));
    let folded = input.collapsed.contains("projects") || sec.collapsed;
    let mut n = 0;
    let mut extra = 0;
    let mut keep = true;
    let mut hidden = Vec::new();
    let mut forced = Vec::new();
    for row in &sec.rows {
        if let Row::Session(sr) = row {
            if sr.depth == 0 {
                forced.push(false);
            }
            if let Some(flag) = forced.last_mut() {
                *flag |= input.selected.as_deref() == Some(row.selection_key())
                    || sr.status != Status::Idle
                    || sr.session.running_children > 0;
            }
        }
    }
    sec.rows.retain(|row| {
        let Row::Session(sr) = row else { return !folded };
        if sr.depth == 0 {
            n += 1;
            let important = forced[n - 1];
            if n > PREVIEW_ROOTS && !important {
                extra += 1;
            }
            keep = !input.collapsed.contains("projects") && (important || (!folded && (all || n <= PREVIEW_ROOTS)));
        }
        if !keep {
            hidden.push((sr.session.server.clone(), sr.session.id.clone()));
        }
        keep
    });
    sec.hidden_sessions = hidden.into();
    if !folded && extra > 0 {
        sec.footer = Some(if all { Footer::Less } else { Footer::More(extra) });
    }
}

pub(crate) fn arrange(input: &ViewInput, sections: &mut Vec<Rc<Section>>) {
    let mut drafts = HashMap::<usize, Vec<Row>>::new();
    let mut projects = HashMap::new();
    if let Some(at) = sections.iter().position(|s| s.kind == SectionKind::Drafts) {
        // Borrow the same (server, project) keys as packages/desktop/apps/desktop/src/
        // shell/navigation/view_model.rs. Unknown projects stay in the loose section.
        projects.extend(input.projects.iter().enumerate().map(|(i, p)| ((p.server.as_str(), p.id.as_ref()), i)));
        let mut loose = sections.remove(at);
        let mut remaining = Vec::new();
        for row in Rc::make_mut(&mut loose).rows.drain(..) {
            if let Row::Draft(d) = &row
                && let Some(pid) = &d.draft.project_id
                && let Some(&project) = projects.get(&(d.draft.server.as_str(), pid.as_ref()))
            {
                drafts.entry(project).or_default().push(row);
            } else {
                remaining.push(row);
            }
        }
        if !remaining.is_empty() {
            Rc::make_mut(&mut loose).rows = remaining;
            let after_pins = usize::from(sections.first().is_some_and(|s| s.kind == SectionKind::Pinned));
            sections.insert(after_pins, loose);
        }
    }
    for sec in sections.iter_mut() {
        let sec = Rc::make_mut(sec);
        if let Some(SectionHeading::Project { server, project_id, shelf, .. }) = &mut sec.heading {
            if let (Some(server), Some(pid)) = (server, project_id)
                && let Some(project) = projects.get(&(server.as_str(), pid.as_str()))
                && let Some(rows) = drafts.remove(project)
            {
                *shelf = None;
                sec.rows.splice(..0, rows);
            }
            page(sec, input);
        } else if sec.kind == SectionKind::Pinned && input.collapsed.contains("pinned") {
            sec.rows.clear();
        }
        super::guides::mark(sec);
    }
    let at = sections
        .iter()
        .position(|s| s.kind == SectionKind::Working)
        .unwrap_or(sections.len());
    sections.insert(at, Rc::new(archive(input)));
}
