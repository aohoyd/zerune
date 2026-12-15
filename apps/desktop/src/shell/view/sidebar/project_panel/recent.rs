use super::*;
use rune_kit::shell::{TabItem, TabItemStatus, TabOrientation, TabStrip};
use crate::popup::{self, Item, Menu};
use crate::session_menu::preferences::{self, Kind};
use crate::session_menu::{Spot, Target};
use crate::tabs::pins::PinRef;

pub(super) fn pinned_strip(s: &App, p: &Pal, strip_key: &str, sessions: &[&SessionInfo], pins: Vec<String>, nav_order: &[String], panel_rows: Option<&[super::PanelRow]>) -> El {
    let here = crate::servers::runtime::active(s).clone();
    let selected = super::pinned_selection(s, panel_rows.is_some());
    let show_hints = crate::tab_hints::shown(s);
    let sel_on = super::super::selection::enabled(s);
    let sel_mod = super::super::selection::mod_held(s);
    let sel_active = super::super::selection::is_active(s);
    let project_panel = s.nav_surface() == crate::tabs::actions::NavSurface::ProjectPanel;
    let items = sessions.iter().enumerate().map(|(index, info)| {
        let target = Target::on(&here, &info.id, Spot::Row);
        let muted = preferences::muted(&here, &info.id);
        let has_draft = super::super::pins::session_has_draft(s, &here, &info.id, selected.as_deref() == Some(info.id.as_str()));
        let raw_mark = status(s, &info.id, false);
        let shortcut = nav_order.iter().take(9).position(|u| crate::tabs::session_uid_eq(&here, &info.id, u)).map(|i| i + 1);
        let sel_key = format!("recent:{}", crate::tabs::session_uid(&here, &info.id));
        let multi_selected = sel_on && super::super::selection::is_selected(s, &sel_key);
        let avatar = || crate::icons::tab_badge(s, p, s.project_for_session(info), &info.title, shortcut, show_hints);
        let branch = panel_rows.and_then(|rows| rows.iter().find(|r| r.info.id == info.id)).and_then(|r| r.expanded.map(|open| (open, r.count)));
        let (item, label) = if project_panel {
            let (item, label) = super::pinned_item(s, p, info, avatar, show_hints && shortcut.is_some(), branch);
            (item, Some(label))
        } else {
            (TabItem::new(info.id.as_str(), crate::tabs::tab_title(&info.title)).status(status(s, &info.id, muted)).avatar(avatar()), None)
        };
        let mut item = item.closable(false).marked(s.kernel.slots.get(&crate::session_menu::MENUS).on.as_ref() == Some(&target) || multi_selected);
        let field = crate::session_menu_view::field(s, p, &target, UI_MED);
        let editing = field.is_some();
        let show_draft = has_draft && !editing;
        let archive = crate::view::tab_strip::archive_button(p, &target, raw_mark, !editing);
        if let Some(field) = field {
            item = item.editor(field);
        }
        let (id, server, count, pal) = (info.id.clone(), here.clone(), sessions.len(), *p);
        item.decorate(move |slot, _| {
            let slot = super::super::pins::decorate_slot_marks(slot, &pal, muted, show_draft, raw_mark);
            let slot = if sel_mod { slot.press_on_down() } else { slot };
            let slot = match label {
                Some(label) => label.decorate(slot, p, muted, editing, archive.is_some()),
                None => slot,
            };
            slot.children(archive.map(|b| b.pin(None, Some(4.0), Some(4.0), None))).non_closable_tab::<App>().on_secondary_press(move |s: &mut App, press: rune::PointerPress, tx: &mut Tx| {
                if super::super::selection::handle_context_menu(s, &sel_key, press, tx) {
                    return;
                }
                open_menu(s, &server, &id, Some((index, count)), false, press, tx);
            })
        })
    });
    let server = here.clone();
    let branches: Vec<_> = panel_rows.into_iter().flatten().filter(|r| r.depth == 0 && r.expanded.is_some()).map(|r| r.info.id.clone()).collect();
    let select_server = server.clone();
    let mut strip = TabStrip::new(strip_key, TabOrientation::Vertical)
        .words(crate::view::tab_strip::tab_words())
        .tabs(items)
        .breaks(panel_rows.map(|rows| super::pin_breaks(s, p, rows)).unwrap_or_default())
        .active(selected)
        .fill(p.bg_deep)
        .close_icon(&ic::XMARK_SMALL)
        .busy_indicator(|k| session_view::style::tab_busy_glyph(k, 14.0))
        .label(t!("sidebar.recent.pinned"))
        .on_select(move |s: &mut App, id, tx| {
            if super::super::selection::handle_press(s, &format!("recent:{}", crate::tabs::session_uid(&select_server, id)), tx) {
                return;
            }
            super::activate(s, id, branches.iter().any(|b| b == id), tx);
        })
        .on_hover(|s: &mut App, id, inside, tx| {
            tx.live_only();
            s.hover_prefetch(id, inside, tx);
        })
        .select_on_drag_start(!session_view::style::touch_controls() && !sel_active)
        .on_reorder(move |s: &mut App, r, _| {
            let mut visible: Vec<_> = pins.iter().map(|id| PinRef::new(server.clone(), id)).collect();
            if r.from < visible.len() && r.to < visible.len() {
                let item = visible.remove(r.from);
                visible.insert(r.to, item);
                crate::tabs::pins::update(s, |doc| doc.reorder(&visible));
            }
        });
    if !sel_mod {
        strip = strip.drag_state(&s.gestures.tab_drag, |s: &mut App| &mut s.gestures.tab_drag);
    }
    let h = rune::memo::layout_with(&format!("{strip_key}-list"), |r| r[3]).unwrap_or(panel_rows.map_or(sessions.len(), |rows| rows.len()) as f32 * if project_panel { 48.0 } else { 28.0 });
    col().key(format!("{strip_key}-box")).w_full().h(h).child(strip.build(&crate::palette::kit(p)))
}

/// A row's mark, as a side tab's (`useSessionTabAvatarState`); a muted session shows no unread
/// dot (`recentRowUnread`).
fn status(s: &App, id: &str, muted: bool) -> Option<TabItemStatus> {
    Some(match s.tab_status(id)? {
        crate::TabStatus::Busy => TabItemStatus::Busy,
        crate::TabStatus::Attention => TabItemStatus::Attention,
        crate::TabStatus::Unread if muted => return None,
        crate::TabStatus::Unread => TabItemStatus::Unread,
        crate::TabStatus::Failed => TabItemStatus::Failed,
    })
}

/// A row's menu (`RecentSessionTab`'s `menu`).
pub(super) fn open_menu(
    s: &mut App,
    server: &opencode_kit::servers::ServerKey,
    id: &str,
    _pinned: Option<(usize, usize)>,
    _consolidated: bool,
    press: rune::PointerPress,
    tx: &mut Tx,
) {
    // `recent-sessions.tsx:1339-1372` (opencode#66576): Rename, Pin/Unpin, Mark read/unread, Mute,
    // Hide, (Move up/down when pinned), ---, Copy >, Export…, ---, Archive, Delete….
    crate::session_menu::hydrate(s);
    let target = Target::on(server, id, Spot::Row);
    let read = crate::session_menu::lines(s, &target).into_iter().find_map(|line| match line {
        crate::session_menu::Line::Item(i) if matches!(i.id, "read" | "unread") => Some(Item::new(i.id, i.title)),
        _ => None,
    });
    let regenerating = s.kernel.slots.get(&crate::session_menu::MENUS).generating(server, id);
    let subagent = crate::servers::runtime::with_server(s, server, |s| s.session(id).is_some_and(|i| i.parent.is_some())).unwrap_or(false);
    let copy_sub = crate::session_menu::copy::submenu(s, server, id);
    let mut menu = Menu::new(t!("command.category.session"))
        .item(Item::new("rename", t!("common.rename")).enabled(!regenerating))
        .item(Item::new("regenerate-title", t!("common.regenerateTitle")).enabled(!subagent && !regenerating));
        for line in crate::tabs::pins::menu_lines(s, server, id) {
            menu = match line {
                crate::session_menu::Line::Extra(i) => menu.item(i),
                crate::session_menu::Line::Sub { id, title, menu: sub } => menu.submenu(id, title, sub),
                crate::session_menu::Line::Sep => menu.separator(),
                crate::session_menu::Line::Item(i) => menu.item(Item::new(i.id, i.title).enabled(i.enabled).danger(i.danger)),
            };
        }
    let muted = preferences::muted(server, id);
    menu = menu
        .items(read)
        .item(Item::new("mute", if muted { t!("sidebar.recent.unmute") } else { t!("sidebar.recent.mute") }))
        .item(Item::new("hide", t!("sidebar.recent.hide")));
    menu = menu.separator();
    if let Some(crate::session_menu::Line::Sub { id: sub_id, title, menu: sub }) = copy_sub {
        menu = menu.submenu(sub_id, title, sub);
    }
    menu = menu
        .item(Item::new("export", format!("{}\u{2026}", t!("common.export"))).enabled(!s.exporting(server, id)))
        .separator()
        .item(Item::new("archive", t!("common.archive")))
        .item(Item::new("delete", format!("{}\u{2026}", t!("common.delete"))).danger(true));
    s.finish_rename(true);
    s.kernel.slots.get_mut(&crate::session_menu::MENUS).on = Some(target.clone());
    tx.instant();
    let (srv, sid) = (server.clone(), id.to_owned());
    popup::open(s, menu, press, tx, move |s: &mut App, picked, tx| {
        s.kernel.slots.get_mut(&crate::session_menu::MENUS).on = None;
        tx.instant();
        let Some(picked) = picked else { return };
        if crate::tabs::pins::run_menu(s, &srv, &sid, picked, tx) {
            return;
        }
        match picked {
            "mute" => preferences::update(s, Kind::Muted, &target.server, &target.id, !muted),
            "hide" => preferences::update(s, Kind::Hidden, &target.server, &target.id, true),
            "archive" => {
                let id = target.id.clone();
                s.archive_session(&id, tx);
            }
            other => crate::session_menu::run(s, &target, other, tx),
        }
    });
}

pub(in super::super) fn open_draft_menu(s: &mut App, uid: &str, press: rune::PointerPress, tx: &mut Tx) {
    let uid = uid.to_owned();
    tx.instant();
    popup::open(
        s,
        Menu::new(t!("sidebar.inbox.section.drafts")).item(Item::new("discard", t!("sidebar.inbox.discardDraft"))),
        press,
        tx,
        move |s: &mut App, picked, tx| {
            if picked == Some("discard") {
                tx.instant();
                s.close_tab(&uid, tx);
            }
        },
    );
}
