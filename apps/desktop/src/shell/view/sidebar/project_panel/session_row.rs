//! Project children follow Zeron's ds/session_row.luau: the elbow meets the first
//! line, the state occupies its trailing edge, and the checkout sits below the title.
use super::*;
use rune_kit::shell::TabItemStatus;
use crate::inbox_model::{InboxStatus, age};
use crate::session_menu::{Spot, Target};

const HEIGHT: f32 = 48.0;
const TITLE: TextStyle = TextStyle::new(13.0, 490.0).lh(17.0);
const META: TextStyle = TextStyle::new(11.0, 440.0).lh(15.0);
const WORKTREE: Icon = Icon {
    name: "project-worktree",
    view: 24.0,
    body: r#"<path d="M3 7a2 2 0 0 1 2-2h3.6l2 2.2H19a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z M9 11v5 M9 13.5h3.5a1.5 1.5 0 0 0 1.5-1.5v-.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
pub(in super::super) fn location(s: &App, p: &Pal, info: &SessionInfo) -> El {
    let server = crate::servers::runtime::active(s);
    let branch = s.sidebar_inbox.branches.get(server, &info.directory);
    #[cfg(not(target_arch = "wasm32"))]
    let requests = s.kernel.slots.get(&crate::session::inbox::branches::requests::WATCHES).borrow();
    #[cfg(not(target_arch = "wasm32"))]
    let branch = if matches!(&*s.source, crate::Source::Live { server, .. } if server.is_local()) {
        requests.label(&info.directory)
    } else { branch };
    let Some(branch) = branch else {
        return el().key("checkout").h(15.0);
    };
    let glyph = if crate::inbox_model::in_worktree(s, info) { &WORKTREE } else { &ic::BRANCH };
    row()
        .key("checkout")
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(4.0)
        .help(format!("{branch}\n{}", info.directory))
        .child(icon(glyph, 11.0).color(p.icon_muted))
        .child(text(branch.to_owned()).font(META).color(p.faint).shrink().truncate())
}

pub(in super::super) enum Indicator {
    Tab(TabItemStatus),
    Completed,
    Age(String),
}

impl Indicator {
    pub(in super::super) fn for_session(s: &App, info: &SessionInfo, (state, since): (InboxStatus, Option<i64>)) -> Self {
        match state {
            InboxStatus::Working => Self::Tab(TabItemStatus::Busy),
            InboxStatus::Input | InboxStatus::Approval => Self::Tab(TabItemStatus::Attention),
            InboxStatus::Failed => Self::Tab(TabItemStatus::Failed),
            InboxStatus::Done if info.outcome.as_deref() == Some("interrupted") => Self::Age(age(InboxStatus::Ready, since, *s.now_ms).unwrap_or_default()),
            InboxStatus::Done if info.idle.is_some() || info.outcome.as_deref() == Some("succeeded") => Self::Completed,
            InboxStatus::Done => Self::Tab(TabItemStatus::Unread),
            InboxStatus::Ready => Self::Age(age(state, since, *s.now_ms).unwrap_or_default()),
        }
    }

    pub(in super::super) fn view(self, p: &Pal) -> El {
        match self {
            Self::Tab(mark) => {
                let words = crate::view::tab_strip::tab_words();
                let label = match mark {
                    TabItemStatus::Busy => words.busy,
                    TabItemStatus::Attention => words.attention,
                    TabItemStatus::Failed => words.failed,
                    TabItemStatus::Unread => words.unread,
                };
                el().size(14.0, 14.0).center().label(label).help(label).child(super::sections::status_mark(p, mark))
            }
            Self::Completed => icon(&ic::CIRCLE_CHECK_BOLD, 14.0).key("status").color(p.success)
                .label(t!("sidebar.inbox.status.done")).help(t!("sidebar.inbox.status.done")),
            Self::Age(label) => text(label).key("age").font(META).color(p.faint),
        }
    }
}

/// Keep the corner's layout while Archive takes its place on hover or keyboard focus.
pub(in super::super) fn corner_indicator(indicator: El, has_archive: bool) -> El {
    if !has_archive { return indicator; }
    let indicator = row().min_w(20.0).justify_end().child(indicator);
    if session_view::style::hover_none() { indicator.opacity(0.0) } else { indicator.group_opacity(1.0, 0.0) }
}

fn guide(p: &Pal, last: bool) -> El {
    // Zeron's ds/tree_line.luau fills the union of the trunk and curved arm once.
    // In row coordinates the trunk spans x=15..16 and the arm ends at (26, 17).
    const THROUGH: Icon = Icon {
        name: "project-tree-through", view: HEIGHT,
        body: r#"<path d="M15 0V48H16V15.19Q17.35 17 20.5 17H26V16H20.5Q16 16 16 11.5V0Z" fill="currentColor"/>"#,
    };
    const END: Icon = Icon {
        name: "project-tree-end", view: HEIGHT,
        body: r#"<path d="M15 0V11.5Q15 17 20.5 17H26V16H20.5Q16 16 16 11.5V0Z" fill="currentColor"/>"#,
    };
    icon(if last { &END } else { &THROUGH }, HEIGHT).key("tree-guide").absolute(0.0, 0.0).color(p.border).a11y_hidden()
}

pub(super) fn pager(p: &Pal, key: &str, label: String, expanded: bool) -> El {
    row().key(format!("{key}-more")).w_full().h(32.0).pl(30.0).center_y().gap(6.0)
        .role("button").label(&label).expanded(expanded).focus_inset(p).radius(7.0).hover(p.hover)
        .child(el().size(16.0, 16.0).center().child(icon(&ic::CHEVRON_DOWN, 12.0).color(p.faint)
            .rotate(if expanded { std::f32::consts::PI } else { 0.0 })))
        .child(text(label).font(TITLE).color(p.faint)).child(guide(p, true))
}

pub(super) fn shortcut_mark(s: &App, p: &Pal, info: &SessionInfo, position: usize) -> Option<El> {
    (position < 9 && crate::tab_hints::shown(s)).then(|| crate::icons::tab_badge(s, p, s.project_for_session(info), &info.title, Some(position + 1), true))
}

pub(super) fn project(s: &App, p: &Pal, info: &SessionInfo, last: bool, position: usize) -> El {
    let server = crate::servers::runtime::active(s).clone();
    let target = Target::on(&server, &info.id, Spot::Row);
    let selected = super::session_selected(s, &info.id);
    let status @ (state, _) = s.inbox_status(info);
    let ink = if selected || state != InboxStatus::Ready { p.text } else { p.muted };
    let mark = shortcut_mark(s, p, info, position).or_else(|| super::vendor(s, info).map(|(id, label)| opencode_ui::widgets::provider_mark(id, p.icon_muted).help(label)));
    let title = crate::tabs::tab_title(&info.title);
    let field = crate::session_menu_view::field(s, p, &target, TITLE);
    let archive = crate::view::tab_strip::archive_button(p, &target, None, field.is_none() && !matches!(state, InboxStatus::Working | InboxStatus::Input | InboxStatus::Approval));
    let name = field.unwrap_or_else(|| text(title.clone()).font(TITLE).color(ink).w_full().truncate_fade().dir(rune::Direction::Auto));
    let first = row()
        .w_full()
        .center_y()
        .gap(6.0)
        .child(el().size(16.0, 16.0).center().children(mark))
        .child(el().grow(1.0).shrink().min_w(0.0).child(name))
        .children(badge::request_badge(s, p, info))
        .child(corner_indicator(Indicator::for_session(s, info, status).view(p), archive.is_some()));
    let open = info.id.clone();
    let menu = open.clone();
    let hover = open.clone();
    let item = col()
        .key(format!("t-{open}"))
        .role("button")
        .label(title)
        .focus_selected(selected)
        .w_full()
        .h(HEIGHT)
        .pl(30.0)
        .pr(8.0)
        .justify_center()
        .radius(7.0)
        .focus_inset(p)
        .hover(p.hover)
        .hover_group_focus()
        .child(first)
        .child(row().w_full().pl(22.0).child(location(s, p, info)))
        .child(guide(p, last))
        .children(archive.map(|b|b.pin(None,Some(6.0),Some(6.0),None)))
        .on_hover_change(move |s: &mut App, inside, _| {
            if inside {
                s.prefetch_session(&hover);
            }
        })
        .on_press_tx(move |s: &mut App, tx| s.open(&open, tx))
        .on_secondary_press(move |s: &mut App, press, tx| recent::open_menu(s, &server, &menu, None, false, press, tx));
    if selected { item.fill(p.pressed) } else { item }
}
