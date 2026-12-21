//! Projects supplies content only. Sessions owns presses, focus, selection and geometry.
use super::super::{
    model::{NavServer, Section, SessionRow, Status},
    row::{AgeBucket, SUB_META, status_mark, subagent_toggle},
    row_actions::ArchiveAction,
};
use crate::{
    App,
    session_menu::{Spot, Target},
    view::{UI_MED, sidebar::project_panel},
};
use opencode_feature_settings::{
    new_navigation::NavigationSettings,
    row_layout::{ItemForm, RowItem},
};
use opencode_ui::palette::Pal;
use rune::{El, Tx, col, el, icon, row, text};
use rune_theme_opencode::icons as ic;

pub(crate) fn lines(nav: &NavigationSettings) -> Option<u8> {
    nav.projects().then(|| {
        nav.project_layout().map_or(2, |l| {
            u8::from(!l.line1.is_empty()) + u8::from(!l.line2.is_empty()) + u8::from(!l.line3.is_empty())
        })
    })
}

pub(in super::super) fn focuses_footer(section: &Section, key: &str) -> bool {
    section.footer.is_some() && key == super::page_key(&section.id)
}

pub(crate) fn footer_height(section: &Section) -> f32 {
    if section.footer.is_some() { 32.0 } else { 0.0 }
}

pub(in super::super) fn activate(
    s: &mut App,
    uid: &str,
    action: ArchiveAction,
    branch: Option<super::super::model::SubagentView>,
    tx: &mut Tx,
) -> bool {
    if let Some(view) = branch
        && s.settings.new_navigation.projects()
        && s.nav_current().as_deref() == Some(uid)
        && let crate::Route::Session { server, id } = &*s.route
        && crate::tabs::session_uid_eq(server, id, uid)
    {
        let key = super::super::nav_key(server, id);
        super::toggle(s, &key, view);
        tx.instant();
        return true;
    }
    if action != ArchiveAction::Unarchive {
        return false;
    }
    super::open_archive(s, uid, crate::session::meta::open::OpenMode::Immediate, tx)
}

pub(crate) fn content(
    s: &App,
    p: &Pal,
    sr: &SessionRow,
    servers: &[NavServer],
    highlighted: bool,
    muted: bool,
    draft: bool,
) -> (Option<El>, El) {
    let n = &sr.session;
    let here = &n.server == crate::servers::runtime::active(s);
    let info = here
        .then(|| {
            s.session_untracked(&n.id).or_else(|| {
                if n.archived {
                    s.inbox_archived().iter().find(|i| i.id == n.id)
                } else {
                    None
                }
            })
        })
        .flatten();
    let shortcut = crate::tab_hints::shown(s)
        .then(|| {
            super::super::cached_view(s)
                .1
                .order
                .iter()
                .take(9)
                .position(|uid| uid == sr.uid())
        })
        .flatten();
    let avatar = if let Some(index) = shortcut {
        Some(text((index + 1).to_string()).font(UI_MED).color(p.faint))
    } else {
        info.and_then(|i| project_panel::vendor(s, i))
            .map(|(provider, label)| opencode_ui::widgets::provider_mark(provider, p.icon_muted).help(label))
    };
    let leading = el().size(16.0, 16.0).center().children(avatar);
    let target = Target::on(&n.server, &n.id, Spot::Row);
    let mut field = crate::session_menu_view::field(s, p, &target, UI_MED);
    let available = sr.can_archive()
        && field.is_none()
        && !sr.archived
        && sr.session.running_children == 0
        && !matches!(sr.status, Status::Working | Status::Question | Status::Approval);
    let controls = if n.archived && field.is_none() {
        Some(super::archive::controls(p, sr))
    } else {
        crate::view::tab_strip::archive_button(p, &target, None, available)
    };
    let mark = match sr.status {
        Status::Idle
            if !n.archived
                && !s.inboxes.is_empty()
                && info.is_some_and(|i| matches!(s.inbox_status(i).0, crate::inbox_model::InboxStatus::Queued(_))) =>
        {
            Some(icon(&ic::CHECK, 14.0).color(p.success))
        }
        Status::Unread if info.is_some_and(|i| i.outcome_str() == Some("interrupted")) => None,
        Status::Unread if info.is_some_and(|i| i.idle.is_some() || i.outcome_str() == Some("succeeded")) => Some(
            icon(&ic::CIRCLE_CHECK_BOLD, 14.0)
                .color(p.success)
                .help(opencode_i18n::t!("sidebar.inbox.status.done")),
        ),
        Status::Idle if muted => Some(crate::view::sidebar::pins::muted_mark(p)),
        Status::Idle if draft => Some(crate::view::sidebar::pins::draft_mark(p)),
        status => status_mark(p, status),
    };
    let layout = s.settings.new_navigation.project_layout();
    let mut badge = info.and_then(|i| project_panel::badge::request_badge(s, p, i));
    let age = || {
        text(AgeBucket::of(s.now_minute_ms(), n.activity).format())
            .font(SUB_META)
            .color(p.faint)
    };
    let indicator = mark.or_else(|| layout.is_none().then(age));
    let mut corner = row()
        .center_y()
        .justify_end()
        .min_w(if n.archived { 48.0 } else { 20.0 })
        .children(indicator);
    if let Some(button) = controls {
        corner = if session_view::style::hover_none() {
            corner.opacity(0.0)
        } else {
            corner.group_opacity(1.0, 0.0)
        };
        corner = row()
            .center_y()
            .child(corner)
            .child(button.pin(None, None, Some(0.0), None));
    }
    let branch = n.branch.as_deref().map(str::to_owned);
    #[cfg(not(target_arch = "wasm32"))]
    let branch = if here && matches!(&*s.source,crate::Source::Live{server,..} if server.is_local()) {
        let watches = s
            .kernel
            .slots
            .get(&crate::session::inbox::branches::requests::WATCHES)
            .borrow();
        watches.label(&n.directory).map(str::to_owned).or(branch)
    } else {
        branch
    };
    let worktree = n.worktree.is_some();
    let meta = |label: &str| {
        text(label.to_owned())
            .font(SUB_META)
            .color(p.faint)
            .shrink()
            .min_w(0.0)
            .truncate()
    };
    let mut toggle = sr.subagents.map(|v| subagent_toggle(p, sr, v));
    let mut stack = col().grow(1.0).shrink().min_w(0.0).gap(3.0);
    let defaults: [&[RowItem]; 3] = [&[RowItem::Title], &[RowItem::Branch], &[]];
    let lanes = layout.map_or(defaults, |l| {
        [l.line1.as_slice(), l.line2.as_slice(), l.line3.as_slice()]
    });
    let mut end = Some(corner);
    for (index, lane) in lanes.into_iter().filter(|lane| !lane.is_empty()).enumerate() {
        let mut line = row().w_full().h(16.0).gap(5.0).center_y();
        for &item in lane {
            let form = layout
                .and_then(|l| item.form_item().map(|f| l.form(f)))
                .unwrap_or(ItemForm::Name);
            let detail = |glyph: &'static rune::Icon, label: &str| {
                row()
                    .shrink()
                    .min_w(0.0)
                    .center_y()
                    .gap(4.0)
                    .child(icon(glyph, 12.0).color(p.icon_muted))
                    .children((form != ItemForm::Icon).then(|| meta(label)))
            };
            match item {
                RowItem::Title => {
                    let title = field.take().unwrap_or_else(|| {
                        text(crate::tabs::tab_title(&n.title))
                            .font(UI_MED)
                            .color(if highlighted || sr.status != Status::Idle {
                                p.text
                            } else {
                                p.muted
                            })
                            .w_full()
                            .truncate_fade()
                            .dir(rune::Direction::Auto)
                    });
                    line = line
                        .child(el().grow(1.0).shrink().min_w(0.0).child(title))
                        .children(badge.take());
                }
                RowItem::Branch => {
                    if let Some(label) = branch.as_deref() {
                        let glyph = if layout.is_none() && worktree {
                            &ic::OUTLINE_WORKTREE
                        } else {
                            &ic::BRANCH
                        };
                        line = line.child(detail(glyph, label).help(format!("{label}\n{}", &*n.directory)));
                    } else if layout.is_none() && worktree {
                        line = line.child(detail(&ic::OUTLINE_WORKTREE, &n.directory));
                    }
                }
                RowItem::Worktree => {
                    if let Some(dir) = &n.worktree {
                        line = line.child(detail(&ic::OUTLINE_WORKTREE, dir));
                    }
                }
                RowItem::ProjectName => {
                    if form == ItemForm::Text {
                        line = line.child(meta(&n.project_name))
                    } else {
                        line = line.child(detail(&ic::FOLDER, &n.project_name))
                    }
                }
                RowItem::Server => {
                    if let Some(server) = servers.iter().find(|sv| sv.key == n.server) {
                        line = line.child(detail(&ic::SERVER, &server.name));
                    }
                }
                RowItem::Time => line = line.child(age()),
                RowItem::Subagents => line = line.children(toggle.take()),
            }
        }
        if index == 0 {
            line = line.children(end.take());
        }
        if (layout.is_none() && index == 1)
            || (index == 0 && layout.is_some_and(|l| l.hidden.contains(&RowItem::Subagents)))
        {
            line = line.children(toggle.take());
        }
        stack = stack.child(line);
    }
    (Some(leading), stack)
}

// Read outside rune::memo so a completed checkout watch invalidates the region.
// Selection changes do not invalidate every project row.
pub(in super::super) fn hash(s: &App, sr: &SessionRow, h: &mut std::hash::DefaultHasher) {
    use std::hash::Hash;
    let n = &sr.session;
    let here = &n.server == crate::servers::runtime::active(s);
    let provider = here.then(|| s.session_untracked(&n.id)).flatten().map(|info| {
        (
            info.agent.as_str(),
            info.outcome_str(),
            info.idle.is_some(),
            info.model.as_deref().map(|m| m.provider.as_str()),
        )
    });
    let slots = &s.kernel.slots;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let watches = &crate::session::inbox::branches::requests::WATCHES;
        let _ = slots.try_get(watches);
        slots.version(watches).hash(h);
    }
    (
        here,
        n.kind,
        provider,
        n.branch.as_deref(),
        n.worktree.as_deref(),
        sr.subagents,
        AgeBucket::of(s.now_minute_ms(), n.activity),
        rune::Tracked::version(&s.settings),
        slots.version(&crate::session_menu::MENUS),
        here && !s.inboxes.is_empty() && s.family_queued(&n.id) > 0,
        crate::tab_hints::shown(s),
    )
        .hash(h);
}
