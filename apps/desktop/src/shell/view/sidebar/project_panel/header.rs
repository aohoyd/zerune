use super::*;
use crate::inbox_model::InboxStatus;
static FOLDS: opencode_kernel::Slot<HashSet<String>> = opencode_kernel::Slot::new();

pub(super) fn folded(s: &App, key: &str) -> bool {
    s.kernel.slots.try_get(&FOLDS).is_some_and(|folds| folds.contains(key))
}

pub(super) fn toggle_fold(s: &mut App, key: &str) {
    let folds = s.kernel.slots.get_or_default(&FOLDS);
    if !folds.remove(key) { folds.insert(key.to_owned()); }
}

pub(super) fn group(s: &App, p: &Pal, key: &str, label: String, project: Option<&model::Project>, collapsed: bool, count: usize) -> El {
    let toggle = key.to_owned();
    let glyph = project.map_or_else(|| icon(&ic::OUTLINE_DOTS, 14.0).color(p.icon_muted), |pr| project_tile(s, p, pr));
    let button = row().key("toggle").role("button").label(label.clone()).expanded(!collapsed)
        .grow(1.0).shrink().min_w(0.0).h_full().px(8.0).gap(8.0).center_y().radius(6.0).focus_inset(p)
        .on_press(move |s: &mut App, tx: &mut Tx| { toggle_fold(s, &toggle); tx.instant(); })
        .child(glyph).child(action_title(|| text(label.clone()).font(UI_MED).color(p.muted).group_color(p.text), 20.0));
    let new = project.map(|pr| {
        let dir = pr.directory.clone();
        crate::view::home::projects::icon_button(p, &format!("{key}-new"), t!("command.session.new"), &ic::EDIT, false)
            .on_press(move |s: &mut App, tx: &mut Tx| s.new_session_in(&dir, tx)).group_opacity(0.0, 1.0)
    });
    row().key(format!("{key}-heading")).w_full().h(28.0).pr(4.0).center_y().radius(6.0).hover(p.hover).hover_group()
        .child(button).children((collapsed && count > 0).then(|| text(count.to_string()).font(UI_SMALL).color(p.faint).group_opacity(1.0, 0.0)))
        .children(new)
}

/// The age beside a row: "now" under a minute ("12s" while working), then m, h, d.
pub fn age(status: InboxStatus, since: Option<i64>, now_ms: i64) -> Option<String> {
    let seconds = ((now_ms - since?) / 1000).max(0);
    Some(match seconds {
        s if s < 60 && status == InboxStatus::Working => opencode_i18n::plural!("sidebar.inbox.elapsed.seconds", s),
        s if s < 60 => opencode_i18n::t!("sidebar.inbox.time.now").into(),
        s if s < 3600 => opencode_i18n::plural!("sidebar.inbox.elapsed.minutes", s / 60),
        s if s < 86_400 => opencode_i18n::plural!("sidebar.inbox.elapsed.hours", s / 3600),
        s => opencode_i18n::plural!("sidebar.inbox.elapsed.days", s / 86_400),
    })
}

/// The Sessions, Pinned and Recent headers (`text-[13px] leading-4 font-medium`).
pub(super) const HEADER: TextStyle = TextStyle::new(13.0, 530.0).lh(16.0).tracking(-0.04);

/// A ghost-muted Button's label.
const BUTTON: TextStyle = TextStyle::new(13.0, 440.0).lh(20.0).tracking(-0.04);

/// A section's title (`SectionHeader`, `recent-sessions.tsx:651-660`): 24 tall, `px-2`.
pub(crate) fn section_title(p: &Pal, key: &str, label: &str) -> El {
    row().key(key.to_owned()).role("heading").label(label.to_owned()).w_full().h(24.0).px(8.0).center_y().child(text(label.to_owned()).font(HEADER).color(p.muted).shrink().truncate())
}

/// A ghost-muted Button: `small` 24 tall, 23 in from the list's start (`ms-[23px] self-start`),
/// or `normal` 28 tall across the list (`w-full justify-start px-2`).
pub(super) fn ghost_button(p: &Pal, key: &str, label: &str, small: bool) -> El {
    let b = row()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .px(8.0)
        .center_y()
        .radius(6.0)
        .focus_inset(p)
        .hover(p.hover)
        .press(p.pressed)
        .child(text(label.to_owned()).font(BUTTON).color(p.muted));
    if small { b.ml(23.0).self_start().h(24.0) } else { b.w_full().h(28.0) }
}
