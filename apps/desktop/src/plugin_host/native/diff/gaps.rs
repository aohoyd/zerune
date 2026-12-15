//! Continuous-mode gap controls. Rune Kit owns the underlying gap state, row layout
//! and 20-line steps (rune-kit-core/src/diff/state/display.rs).
use crate::{App, code_view::DiffDocState, palette::Pal, review::REVIEW, view::UI_SMALL};
use rune::{El, Icon, Tx, col, icon, row, text};
use rune_kit::diff::{DiffRowKind, DiffRowMeta, EXPAND_STEP, Expand, Side};

static EXPAND_UP: Icon = Icon {
    name: "oc-diff-expand-up",
    view: 16.0,
    body: r#"<path fill="currentColor" d="M3.47 5.47a.75.75 0 0 1 1.06 0L8 8.94l3.47-3.47a.75.75 0 1 1 1.06 1.06l-4 4a.75.75 0 0 1-1.06 0l-4-4a.75.75 0 0 1 0-1.06"/>"#,
};
static EXPAND_DOWN: Icon = Icon {
    name: "oc-diff-expand-down",
    view: 16.0,
    body: r#"<g transform="matrix(1 0 0 -1 0 16)"><path fill="currentColor" d="M3.47 5.47a.75.75 0 0 1 1.06 0L8 8.94l3.47-3.47a.75.75 0 1 1 1.06 1.06l-4 4a.75.75 0 0 1-1.06 0l-4-4a.75.75 0 0 1 0-1.06"/></g>"#,
};

use opencode_code_view::diff::review_context::{self, Action};

fn activate(app: &mut App, sid: &str, file: usize, gap: usize, action: Action, tx: &mut Tx) {
    if app.active_session_id() != Some(sid) {
        return;
    }
    let Some(sr) = app.kernel.slots.get_mut(&REVIEW).sessions.get_mut(sid) else { return };
    if !sr.git.continuous() {
        return;
    }
    let doc = sr.display_mut();
    let fetch = review_context::apply(doc, file, gap, action, tx.mods().shift);
    if fetch {
        app.request_review_file_text(file);
    }
    tx.instant();
}

pub(in crate::plugin_host::native) fn decorate(
    sid: &str,
    p: &Pal,
    doc: &DiffDocState,
    meta: DiffRowMeta,
    line: El,
) -> El {
    let file = meta.file;
    let hunks = &doc.files()[file].hunks;
    let gap = match meta.kind {
        DiffRowKind::Gap(gap) => gap,
        DiffRowKind::Line if doc.can_expand(file) => {
            let Some(n) = meta.new_line else { return line };
            let gap = hunks.partition_point(|h| h.end_u64(Side::New) <= u64::from(n));
            let first = gap.checked_sub(1).map_or(1, |i| hunks[i].end_u64(Side::New));
            if first != u64::from(n)
                || hunks.get(gap).is_some_and(|h| h.first(Side::New) <= n)
                || doc.hidden(file, gap) != Some(0)
            {
                return line;
            }
            gap
        }
        _ => return line,
    };
    let button = |action: Action, label: String, face: El| {
        let owner = sid.to_owned();
        row()
            .role("button")
            .label(label.clone())
            .help(label)
            .focusable(true)
            .h(24.)
            .px(6.)
            .center()
            .radius(5.)
            .hover(p.hover)
            .child(face)
            .on_press(move |app: &mut App, tx: &mut Tx| activate(app, &owner, file, gap, action, tx))
    };
    let hidden = doc.hidden(file, gap).unwrap_or_default();
    let mut bar = row().w_full().h(32.).center_y().pl(10.).gap(4.).fill(p.diff.separator);
    if hidden > 0 {
        let step = hidden.min(EXPAND_STEP);
        if gap > 0 {
            bar = bar.child(button(
                Action::Reveal(Expand::Down),
                opencode_i18n::t!("rune.diff.showBelow", count = step),
                icon(&EXPAND_UP, 16.).color(p.muted),
            ));
        }
        if gap < hunks.len() {
            bar = bar.child(button(
                Action::Reveal(Expand::Up),
                opencode_i18n::t!("rune.diff.showAbove", count = step),
                icon(&EXPAND_DOWN, 16.).color(p.muted),
            ));
        }
        let label = if hidden == 1 { "1 unmodified line".to_owned() } else { format!("{hidden} unmodified lines") };
        return bar.child(button(Action::Around, label.clone(), text(label).font(UI_SMALL).color(p.muted)));
    }
    let label = opencode_i18n::t!("rune.diff.hideUnmodified").to_owned();
    col()
        .w_full()
        .child(bar.child(button(Action::Refold, label.clone(), text(label).font(UI_SMALL).color(p.muted))))
        .child(line)
}
