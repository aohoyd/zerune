//! Project children follow Zeron's ds/session_row.luau: the elbow meets the first
//! line, the state occupies its trailing edge, and the checkout sits below the title.
use super::*;
use rune_kit::shell::TabItemStatus;
use crate::inbox_model::InboxStatus;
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
    let glyph = if s.inbox_entry_of(server, &info.id).is_some_and(|e| e.worktree) { &WORKTREE } else { &ic::BRANCH };
    row()
        .key("checkout")
        .shrink()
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
            InboxStatus::Queued(_) => Self::Tab(TabItemStatus::Saved),
            InboxStatus::Working => Self::Tab(TabItemStatus::Busy),
            InboxStatus::Input | InboxStatus::Approval => Self::Tab(TabItemStatus::Attention),
            InboxStatus::Failed => Self::Tab(TabItemStatus::Failed),
            InboxStatus::Done if info.outcome_str() == Some("interrupted") => Self::Age(age(InboxStatus::Ready, since, *s.now_ms).unwrap_or_default()),
            InboxStatus::Done if info.idle.is_some() || info.outcome_str() == Some("succeeded") => Self::Completed,
            InboxStatus::Done => Self::Tab(TabItemStatus::Unread),
            InboxStatus::Ready => Self::Age(age(state, since, *s.now_ms).unwrap_or_default()),
        }
    }

    pub(in super::super) fn view(self, p: &Pal) -> El {
        match self {
            Self::Tab(mark) => {
                let words = crate::view::tab_strip::tab_words();
                let label = match mark {
                    TabItemStatus::Saved => words.saved,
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

const INDENT: f32 = 14.0;

// The 1 pt trunk sits on the parent avatar's centerline. The 5 pt elbow
// leaves room before the next 16 pt avatar, one indentation level farther in.
fn child_elbow(p: &Pal, x: f32, last: bool) -> El {
    const THROUGH: Icon = Icon { name: "subchat-through", view: HEIGHT,
        body: r#"<path d="M.5 0V48M.5 12Q.5 16.5 5 16.5" fill="none" stroke="currentColor"/>"# };
    const END: Icon = Icon { name: "subchat-end", view: HEIGHT,
        body: r#"<path d="M.5 0V12Q.5 16.5 5 16.5" fill="none" stroke="currentColor"/>"# };
    icon(if last { &END } else { &THROUGH }, HEIGHT).key("tree-guide").absolute(x, 0.0).color(p.border).a11y_hidden()
}

pub(super) fn stem(p: &Pal, x: f32, top: f32) -> El {
    el().key("subchat-stem").pin(Some(x), Some(top), None, Some(0.0)).w(1.0).fill(p.border).a11y_hidden()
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

pub(super) fn project(s: &App, p: &Pal, entry: &listing::SessionRow, position: usize, root_avatar: f32) -> El {
    let info = entry.info;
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
    let depth = entry.depth as f32;
    let avatar = root_avatar + INDENT * depth;
    let trunk = |level: usize| if level == 0 { 15.0 } else { root_avatar - 0.5 + INDENT * (level - 1) as f32 };
    let branch = entry.expanded.is_some();
    let disclosure = entry.expanded.map(|open| disclosure(s, p, info, open, entry.count));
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
        .pl(avatar - 8.0)
        .pr(8.0)
        .justify_center()
        .radius(7.0)
        .focus_inset(p)
        .hover(p.hover)
        .hover_group_focus()
        .child(first)
        .child(row().w_full().pl(22.0).center_y().gap(4.0).child(location(s, p, info)).children(disclosure))
        .child(if entry.depth == 0 { guide(p, entry.last) } else { child_elbow(p, trunk(entry.depth), entry.last) })
        .children((entry.expanded == Some(true)).then(|| stem(p, avatar - 0.5, 27.5)))
        .children((0..entry.depth).filter(|n| entry.guides & (1 << n) != 0).map(|n|
            el().absolute(trunk(n), 0.0).size(1.0, HEIGHT).fill(p.border).a11y_hidden()))
        .children(archive.map(|b|b.pin(None,Some(6.0),Some(6.0),None)))
        .on_hover_change(move |s: &mut App, inside, _| {
            if inside {
                s.prefetch_session(&hover);
            }
        })
        .on_press(move |s: &mut App, tx: &mut rune::Tx| super::activate(s, &open, branch, tx))
        .on_secondary_press(move |s: &mut App, press, tx| recent::open_menu(s, &server, &menu, None, false, press, tx));
    if selected { item.fill(p.pressed) } else { item }
}

pub(super) fn draft(s: &App, p: &Pal, tab: &crate::tabs::Tab, position: usize, tree_end: Option<bool>) -> El {
    let selected = !s.settings_open() && matches!(&*s.route, Route::Draft(id) if id == &tab.id);
    let title = crate::tabs::draft_title(s.draft_text(&tab.id).as_deref());
    let open = tab.uid();
    let menu = open.clone();
    let mark = if position < 9 && crate::tab_hints::shown(s) { text((position + 1).to_string()).font(UI_SMALL).color(p.faint) } else { icon(&crate::view::tab_strip::DRAFT_PENCIL, 16.0).color(p.icon_muted) };
    let label = t!("rune.search.draft");
    let item = row().key(format!("project-draft-{open}")).role("button").label(format!("{title}, {label}"))
        .focus_selected(selected).focus_inset(p).radius(7.0).hover(p.hover).w_full().h(32.0)
        .pl(if tree_end.is_some() { 30.0 } else { 8.0 }).pr(8.0).gap(6.0).center_y()
        .child(mark).child(text(title).font(TITLE).color(p.text).grow(1.0).shrink().min_w(0.0).truncate_fade())
        .child(text(label).font(META).color(p.faint))
        .children(tree_end.map(|last| guide(p, last).h(32.0)))
        .on_press(move |s: &mut App, tx: &mut rune::Tx| s.select_tab(&open, tx))
        .on_secondary_press(move |s: &mut App, press, tx| recent::open_draft_menu(s, &menu, press, tx));
    if selected { item.fill(p.pressed) } else { item }
}

pub(super) fn disclosure(_s: &App, p: &Pal, info: &SessionInfo, expanded: bool, count: usize) -> El {
    let parent = info.id.clone();
    let label = if expanded {
        t!("rune.activity.hideSubchats", count = count.to_string())
    } else {
        t!("rune.activity.showSubchats", count = count.to_string())
    };
    row().key("subchats").role("button").expanded(expanded).label(&label).help(label)
        .h(16.0).px(3.0).center_y().gap(3.0).focus_inset(p).hover(p.hover)
        .child(icon(&ic::SPEECH_BUBBLE, 11.0).color(p.faint)).child(text(count.to_string()).font(META).color(p.faint))
        .on_press(move |s: &mut App, tx: &mut rune::Tx| super::toggle(s, &parent, tx))
}
