//! packages/desktop/crates/opencode-code-view/src/diff/view.rs delegates the wide
//! gutter to Rune Kit. Its comment callback only fires for clicks. Use the row
//! decorator for pointer capture, keeping the native keyboard and comment actions.

use std::rc::Rc;
use rune::{Color, Drag, El, Phase, Tx, col, el};
use rune_kit::diff::{DiffLine, DiffMode, DiffRowKind, DiffRowMeta, LineRange, LineRef, Side};
use rune_kit::line_selection::{LineEvent, LineSelection};
use super::{DiffDocState, GetMut, LINE_H, LineNotes, diff_range};

#[derive(Clone)]
enum Scope {
    Viewer(Rc<str>),
    Flat(Option<Rc<str>>),
}

pub(super) struct Handles<S> {
    get: GetMut<S>,
    notes: Rc<dyn LineNotes<S>>,
    scope: Scope,
}

impl<S: 'static> Handles<S> {
    pub(super) fn new(get: GetMut<S>, notes: Rc<dyn LineNotes<S>>, key: String) -> Self {
        Self { get, notes, scope: Scope::Viewer(key.into()) }
    }

    pub(super) fn narrow(get: GetMut<S>, notes: Rc<dyn LineNotes<S>>, prefix: Option<Rc<str>>) -> Self {
        Self { get, notes, scope: Scope::Flat(prefix) }
    }

    pub(super) fn decorate(&self, doc: &DiffDocState, meta: DiffRowMeta, gutter: f32, accent: Color, line: El) -> El {
        if meta.kind != DiffRowKind::Line { return line; }
        // rune-kit-core/src/diff/view/rows.rs puts a 16pt button 10pt
        // inside the gutter, centered on the first visual line on each side.
        let split = doc.mode() == DiffMode::Split && doc.single_column(meta.file).is_none();
        let mut handles = el().absolute(0.0, 0.0).w_full().h(LINE_H);
        for (side, number) in [(Side::Old, meta.old_line), (Side::New, meta.new_line)] {
            let Some(number) = number else { continue };
            if !split && side == Side::Old && meta.new_line.is_some() { continue; }
            let at = LineRef::new(side, number);
            let key = if side == Side::Old { "plus-old" } else { "plus-new" };
            let mut handle = crate::notes::diff_plus_handle(accent)
                .key(key).absolute(gutter - 10.0, (LINE_H - 16.0) / 2.0);
            if split && side == Side::New {
                handle = handle.left_frac(0.5).ml(gutter - 10.0);
            }
            handles = handles.child(self.bind(handle, meta.file, at));
        }
        col().w_full().data(meta).child(line).child(rune_kit::diff::DiffView::<S>::sticky_annotation(doc, handles))
    }

    pub(super) fn bind(&self, handle: El, file: usize, at: LineRef) -> El {
        let (get, notes, scope) = (self.get.clone(), self.notes.clone(), self.scope.clone());
        handle.on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
            tx.instant();
            let origin = DiffLine { file, at };
            match d.phase {
                Phase::Down => {
                    tx.clear_text_selection();
                    let doc = get(s);
                    doc.plus_drag = crate::notes::begin_plus(origin, doc.selection().map(LineRange::lines));
                    doc.state.set_selection(Some(LineRange::line(file, at)));
                }
                Phase::Move => {
                    let [x, y] = d.window_point();
                    let get = get.clone();
                    let scope_check = scope.clone();
                    let picked = move |s: &mut S, hit: Option<rune::Picked>, _: &mut Tx| {
                        let Some(hit) = hit else { return };
                        if let Scope::Flat(Some(prefix)) = &scope_check
                            && !hit.path().split('/').any(|k| k.starts_with(prefix.as_ref())) { return; }
                        let Some(m) = hit.data::<DiffRowMeta>().filter(|m| m.file == file) else { return };
                        let doc = get(s);
                        // Match bind_narrow_drag in packages/desktop/crates/opencode-code-view/src/diff/view.rs.
                        // Only a split view has a separate column to stay in.
                        let side = if matches!(scope_check, Scope::Viewer(_)) && doc.mode() == DiffMode::Split {
                            at.side
                        } else if m.new_line.is_some() { Side::New } else { Side::Old };
                        let Some(line) = (match side { Side::Old => m.old_line, Side::New => m.new_line }) else { return };
                        let to = DiffLine { file, at: LineRef::new(side, line) };
                        let _ = doc.plus_drag.step(LineEvent::Move { at: to }, |_| None);
                        if let LineSelection::Dragging { selected, .. } = doc.plus_drag {
                            doc.state.set_selection(Some(selected.into()));
                        }
                    };
                    match &scope {
                        Scope::Viewer(key) => tx.element_at_in(key.as_ref(), x, y, picked),
                        Scope::Flat(_) => tx.element_at(x, y, picked),
                    }
                }
                Phase::Up => {
                    let doc = get(s);
                    let mut gesture = std::mem::take(&mut doc.plus_drag);
                    if !gesture.tracking() { return; }
                    if d.cancelled() {
                        let _ = gesture.step(LineEvent::Cancel, |_| None);
                        doc.state.set_selection(gesture.selected().map(LineRange::from));
                        return;
                    }
                    let Some(path) = doc.files().get(file).map(|f| f.path().to_owned()) else { return };
                    if let LineSelection::Dragging { selected, .. } = gesture {
                        notes.plus_range(s, &path, diff_range(selected.into()), tx);
                    }
                }
            }
        })
    }
}
