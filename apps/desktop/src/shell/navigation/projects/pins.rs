//! Keep upstream pin groups and their drag handles. Only change the row content.
use super::super::{
    cached_view,
    model::{ListView, Row, SectionKind, SessionRow, ViewInput},
    row::{Shown, render_row},
};
use crate::{App, tabs::pins::PinRef};
use opencode_ui::{palette::Pal, virtual_key::with_stack_key_parts};
use rune::{El, col};
use std::{collections::HashMap, ops::Range, rc::Rc};

pub(crate) struct Pins {
    input: Rc<ViewInput>,
    list: Rc<ListView>,
    roots: HashMap<Rc<str>, Range<usize>>,
    section: usize,
}

impl Pins {
    pub(crate) fn read(s: &App) -> Option<Self> {
        if !s.settings.new_navigation.projects() {
            return None;
        }
        let (input, list) = cached_view(s);
        let section = list.sections.iter().position(|sec| sec.kind == SectionKind::Pinned)?;
        // Index each root and its contiguous descendants together. Measure, hash,
        // draw and nesting all consult the same immutable navigation view.
        let rows = &list.sections[section].rows;
        let mut roots = HashMap::new();
        let mut end = rows.len();
        for (i, row) in rows.iter().enumerate().rev() {
            match row {
                Row::Session(sr) if sr.depth > 0 => continue,
                Row::Session(sr) => { roots.insert(Rc::clone(&sr.session.key), i..end); }
                Row::Draft(_) => {}
            }
            end = i;
        }
        Some(Self {
            input,
            list,
            roots,
            section,
        })
    }

    fn rows(&self, r: &PinRef) -> Option<&[Row]> {
        // Use the full navigation key, including the server, as in
        // packages/desktop/apps/desktop/src/shell/navigation/mod.rs::nav_key_in.
        with_stack_key_parts(&[r.server.as_str(), "\0", &r.session_id], |key| {
            let range = self.roots.get(key)?;
            self.list.sections[self.section].rows.get(range.clone())
        })
    }

    pub(crate) fn root(&self, r: &PinRef) -> Option<&SessionRow> {
        match self.rows(r)?.first()? {
            Row::Session(sr) => Some(sr),
            _ => None,
        }
    }

    pub(crate) fn hash(&self, s: &App, r: &PinRef, h: &mut std::hash::DefaultHasher) {
        use std::hash::Hash;
        if let Some(sr) = self.root(r) {
            super::row::hash(s, sr, h);
            (sr.status, sr.session.archived, sr.session.title.as_ref()).hash(h);
        }
    }

    pub(crate) fn draw(&self, s: &App, p: &Pal, r: &PinRef, item: El, highlighted: bool, draft: bool) -> El {
        let Some(sr) = self.root(r) else { return item };
        let muted = crate::session_menu::preferences::muted(&r.server, &r.session_id);
        let (avatar, body) = super::row::content(s, p, sr, &self.input.servers, highlighted, muted, draft);
        item.items_start().py(6.0).children(avatar).child(body)
    }

    pub(crate) fn nest(&self, s: &App, p: &Pal, r: &PinRef, root: El) -> El {
        let Some(rows) = self.rows(r).filter(|rows| rows.len() > 1) else {
            return root;
        };
        let nav = &s.settings.new_navigation;
        let shown = Shown::of(nav, self.input.servers.len());
        let Row::Session(sr) = &rows[0] else { return root };
        let root = super::guides::session(p, root, sr, false, true);
        let mut stack = col().w_full().gap(super::super::row::ROW_GAP).child(root);
        for (i, child) in rows.iter().enumerate().skip(1) {
            let next = rows.get(i + 1).and_then(|row| match row {
                Row::Session(sr) => Some(sr.depth),
                _ => None,
            });
            let selected = self.input.selected.as_deref() == Some(child.selection_key());
            let el = render_row(
                s,
                p,
                child,
                selected,
                next,
                i,
                rows.len() - 1,
                shown,
                &self.input.servers,
                false,
                false,
                &nav.row_actions,
                false,
            );
            stack = stack.child(rune::el().key(child.vkey("pinned")).w_full().child(el));
        }
        stack
    }
}

/// A folded group keeps the nearest pinned ancestor of the selection. If
/// the selected child is pinned separately, its own group wins.
pub(crate) fn keeps_group_open(s: &App, pin: &PinRef) -> bool {
    use crate::tabs::pins;
    if !s.settings.new_navigation.projects() || s.narrow() {
        return pins::is_current(s, pin);
    }
    let crate::Route::Session { server, id } = &*s.route else {
        return false;
    };
    if s.settings_open() || server != &pin.server {
        return false;
    }
    let doc = &pins::state(s).doc;
    s.ancestors(super::selected(s, id))
        .find(|ancestor| doc.is_pinned_on(server, ancestor))
        .is_some_and(|ancestor| ancestor == pin.session_id.as_str())
}

pub(crate) fn is_selected(s: &App, pin: &PinRef) -> bool {
    if !s.settings.new_navigation.projects() || s.narrow() {
        return crate::tabs::pins::is_current(s, pin);
    }
    !s.settings_open()
        && matches!(&*s.route, crate::Route::Session { server,id }
        if *server == pin.server && super::selected(s,id) == pin.session_id.as_str())
}
