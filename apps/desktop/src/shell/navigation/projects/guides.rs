//! The former Projects tree used Zeron's ds/tree_line.luau elbows. Paint each
//! segment with its row so packages/desktop/apps/desktop/src/shell/navigation/list.rs
//! can replace offscreen rows with spacers without changing the visible branches.
use super::super::{
    model::{Row, Section, SessionRow},
    row::ROW_GAP,
};
use crate::view::sidebar::section_head::{GROUP_INDENT, PAD_START};
use opencode_ui::palette::Pal;
use rune::{El, Icon, el, icon};

/// Walk the displayed tree backwards after folding and paging. Each bit marks
/// a level with a later sibling, including the pager at the project level.
/// The tree is bounded at 32 child levels plus the root.
pub(super) fn mark(section: &mut Section) {
    let mut later = u64::from(section.footer.is_some());
    for row in section.rows.iter_mut().rev() {
        let Row::Session(sr) = row else { continue };
        let level = 1u64 << sr.depth;
        later &= (level << 1) - 1;
        sr.guides = later;
        later |= level;
    }
}

pub(in super::super) fn start(depth: usize) -> f32 {
    PAD_START + 16.0 * depth as f32
}

// The vertical and curved portions share a single fill at the junction.
// The first 3 pt cover ROW_GAP. The arm meets the 16 pt icon at row y=14.
const THROUGH: Icon = Icon {
    name: "project-guide-through",
    view: 20.0,
    body: r#"<path d="M0 0V20H1V15.19Q2.35 17 5.5 17H12V16H5.5Q1 16 1 11.5V0Z" fill="currentColor"/>"#,
};
const END: Icon = Icon {
    name: "project-guide-end",
    view: 20.0,
    body: r#"<path d="M0 0V11.5Q0 17 5.5 17H12V16H5.5Q1 16 1 11.5V0Z" fill="currentColor"/>"#,
};
const CHILD_THROUGH: Icon = Icon {
    name: "project-child-through",
    view: 20.0,
    body: r#"<path d="M0 0V20H1V15.19Q2.35 17 5.5 17H6V16H5.5Q1 16 1 11.5V0Z" fill="currentColor"/>"#,
};
const CHILD_END: Icon = Icon {
    name: "project-child-end",
    view: 20.0,
    body: r#"<path d="M0 0V11.5Q0 17 5.5 17H6V16H5.5Q1 16 1 11.5V0Z" fill="currentColor"/>"#,
};

fn rail(p: &Pal, x: f32, top: f32) -> El {
    el().pin(Some(x), Some(top), None, Some(0.0))
        .w(1.0)
        .fill(p.border)
        .a11y_hidden()
}

fn elbow(wrap: El, p: &Pal, x: f32, child: bool, through: bool) -> El {
    let glyph = match (child, through) {
        (false, true) => &THROUGH,
        (false, false) => &END,
        (true, true) => &CHILD_THROUGH,
        (true, false) => &CHILD_END,
    };
    wrap.child(
        icon(glyph, glyph.view)
            .key("tree-guide")
            .absolute(x, -ROW_GAP)
            .mirror_in_rtl()
            .color(p.border)
            .a11y_hidden(),
    )
    .children(through.then(|| rail(p, x, glyph.view - ROW_GAP)))
}

pub(super) fn pager(p: &Pal, button: El) -> El {
    el().w_full().pl(GROUP_INDENT).child(button).child(
        icon(&END, END.view)
            .key("tree-guide")
            .absolute(PAD_START + 7.0, 0.0)
            .mirror_in_rtl()
            .color(p.border)
            .a11y_hidden(),
    )
}

pub(in super::super) fn draft(p: &Pal, item: El, through: bool) -> El {
    elbow(
        el().w_full().pl(GROUP_INDENT).child(item),
        p,
        PAD_START + 7.0,
        false,
        through,
    )
}

pub(in super::super) fn session(
    p: &Pal,
    item: El,
    sr: &SessionRow,
    project: bool,
    expanded: bool,
) -> El {
    if !project && sr.depth == 0 && !expanded {
        return item;
    }
    let indent = if project { GROUP_INDENT } else { 0.0 };
    let x = |level| {
        if level == 0 {
            PAD_START + 7.0
        } else {
            indent + start(level - 1) + 7.0
        }
    };
    let mut wrap = el().w_full().pl(indent).child(item);
    let continues = |level: usize| sr.guides & (1u64 << level) != 0;
    if project || sr.depth > 0 {
        wrap = elbow(wrap, p, x(sr.depth), sr.depth > 0, continues(sr.depth));
    }
    for level in usize::from(!project)..sr.depth {
        if continues(level) {
            wrap = wrap.child(rail(p, x(level), -ROW_GAP));
        }
    }
    if expanded {
        wrap = wrap.child(rail(p, x(sr.depth + 1), 25.0));
    }
    wrap
}
