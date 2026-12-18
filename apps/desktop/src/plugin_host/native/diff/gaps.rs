//! Continuous Review combines changes omitted by the comments filter with
//! context from packages/gui-plugins/src/review/panel.tsx in one control.
use crate::{
    App,
    palette::Pal,
    review::{CommentFold, Gap, SessionReview, press_gap},
    view::UI_SMALL,
};
use rune::{El, Icon, Tx, col, icon, row, text};
use rune_kit::diff::{DiffRowKind, DiffRowMeta, EXPAND_STEP};

static EXPAND: Icon = Icon {
    name: "oc-review-expand",
    view: 16.0,
    body: r#"<path d="M5 5.5 8 2.5l3 3M5 10.5l3 3 3-3M8 3v10" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

#[derive(Clone, Copy)]
pub(in crate::plugin_host::native) enum Owner<S> {
    Session(S),
    Custom(u64),
}

impl Owner<&str> {
    pub(in crate::plugin_host::native) fn owned(self) -> Owner<std::rc::Rc<str>> {
        match self {
            Self::Session(sid) => Owner::Session(sid.into()),
            Self::Custom(id) => Owner::Custom(id),
        }
    }
}

pub(in crate::plugin_host::native) fn decorate(
    owner: Owner<&str>,
    p: &Pal,
    sr: &SessionReview,
    meta: DiffRowMeta,
    line: El,
) -> El {
    let file = meta.file;
    let control = |fold: CommentFold| bar(owner, p, file, Gap::Comments(fold.index), fold.hidden);
    let before = sr.comment_fold(meta, false);
    if let DiffRowKind::Gap(gap) = meta.kind {
        if let Some(fold) = before {
            return control(fold);
        }
        let hidden = sr.display().hidden(file, gap).unwrap_or_default();
        return bar(owner, p, file, Gap::Context(gap), hidden);
    }
    let after = sr.comment_fold(meta, true);
    if before.is_none() && after.is_none() {
        return line;
    }
    col().w_full().children(before.map(control)).child(line).children(after.map(control))
}

fn bar(owner: Owner<&str>, p: &Pal, file: usize, gap: Gap, hidden: u32) -> El {
    let target = owner.owned();
    let press = move |app: &mut App, tx: &mut Tx, double| match &target {
        Owner::Session(sid) => press_gap(app, sid, file, gap, double, tx),
        Owner::Custom(id) => super::super::custom_diff::request::gap(app, *id, file, gap, double, tx),
    };
    let double = press.clone();
    let label = if hidden == 1 {
        opencode_i18n::t!("rune.diff.hiddenLine").to_owned()
    } else {
        opencode_i18n::t!("rune.diff.hiddenLines", count = hidden)
    };
    let help = if hidden > EXPAND_STEP {
        opencode_i18n::t!("rune.diff.expandGap", count = EXPAND_STEP)
    } else {
        opencode_i18n::t!("rune.diff.showUnmodified").to_owned()
    };
    row()
        .w_full()
        .h(opencode_code_view::LINE_H)
        .center_y()
        .pl(16.)
        .gap(8.)
        .fill(p.diff.separator)
        .hover(p.hover)
        .role("button")
        .focusable(true)
        .label(label.clone())
        .help(help)
        .child(icon(&EXPAND, 16.).color(p.muted))
        .child(text(label).font(UI_SMALL).color(p.muted))
        .on_press(move |app: &mut App, tx: &mut Tx| press(app, tx, false))
        .on_double_press(move |app: &mut App, tx: &mut Tx| double(app, tx, true))
}
