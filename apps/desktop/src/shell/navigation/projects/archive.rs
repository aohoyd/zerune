use super::super::model::{Section, SessionRow};
use super::{Footer, tree};
use crate::App;
use opencode_i18n::t;
use opencode_ui::{focus::FocusExt, palette::Pal};
use rune::{El, Tx, row, text};
use rune_theme_opencode::icons as ic;

pub(super) fn controls(p: &Pal, sr: &SessionRow) -> El {
    use crate::view::home::projects::icon_button;
    let (server, id) = (sr.session.server.clone(), sr.session.id.clone());
    let restore = icon_button(
        p,
        "restore",
        t!("sidebar.inbox.unarchive"),
        &ic::ARROW_UNDO_DOWN,
        None,
    )
    .focusable(true)
    .focus_inset(p)
    .on_press(move |s: &mut App, _: &mut Tx| {
        crate::servers::runtime::with_server(s, &server, |s| s.unarchive_session(&id));
    });
    let (server, id) = (sr.session.server.clone(), sr.session.id.clone());
    let delete = icon_button(p, "delete", t!("common.delete"), &ic::XMARK_SMALL, None)
        .focusable(true)
        .focus_inset(p)
        .on_press(move |s: &mut App, _: &mut Tx| s.ask_delete_on(&server, &id));
    session_view::style::hover_reveal(row().center_y().child(delete).child(restore))
}

pub(in super::super) fn footer(p: &Pal, section: &Section) -> Option<El> {
    let footer = section.footer?;
    let label = match footer {
        Footer::More(n) => format!("{} ({n})", t!("sidebar.inbox.showMore")),
        Footer::Less => t!("sidebar.inbox.showLess").to_owned(),
        Footer::Archive => t!("common.viewAll").to_owned(),
    };
    let key = tree::page_key(&section.id);
    let button = row()
        .key(key.clone())
        .role("button")
        .label(&label)
        .w_full()
        .h(32.0)
        .center_y()
        .pl(8.0)
        .focus_inset(p)
        .hover(p.hover)
        .radius(6.0)
        .child(text(label).font(crate::view::UI_MED).color(p.faint))
        .on_press(move |s: &mut App, tx: &mut Tx| match footer {
            Footer::Archive => s.open_archived_search(tx),
            Footer::More(_) => {
                super::super::state_mut(s).collapsed.insert(key.clone());
            }
            Footer::Less => {
                super::super::state_mut(s).collapsed.remove(&key);
            }
        });
    Some(match footer {
        Footer::Archive => button,
        Footer::More(_) | Footer::Less => super::guides::pager(p, button),
    })
}
