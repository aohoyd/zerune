use rune::{El, TextStyle, Tx, col, row, text};
use crate::{TimelineHost, focus::FocusExt, palette::Pal};

/// A host may supply compact summaries without fetching file contents. The
/// key is opaque to the timeline and identifies the comparison on press.
#[derive(Clone, Copy, Hash)]
pub struct Summary {
    pub key: i64,
    pub files: u32,
    pub additions: u32,
    pub deletions: u32,
}

pub trait AnswerDiffs {
    /// Changes only when the visible summaries or their keys change.
    fn stamp(&self) -> u64;
    fn for_answer(&self, message: &str) -> Option<Summary>;
    fn visit(&self, visit: &mut dyn FnMut(&str, Summary));
}

pub(crate) fn answer_button<S: TimelineHost>(
    p: &Pal, session: &str, answer: &str, summary: Summary,
) -> El {
    let Summary { key, files, additions, deletions } = summary;
    let (session, answer) = (session.to_owned(), answer.to_owned());
    // packages/desktop/crates/session-view/src/turn_diff.rs uses the Changed
    // files header and its line totals even before any patches are loaded.
    let title = opencode_i18n::plural!("ui.sessionTurn.diffs.changed", files as usize);
    let font = TextStyle::new(12.0, 440.0).lh(18.0).features("'tnum' 1");
    row().key("turn-diff-head").role("button")
        .label(format!("{title} · +{additions} −{deletions}"))
        .h(crate::working::COPY).gap(4.0).px(4.0).center_y().shrink().min_w(0.0)
        .radius(4.0).hover(p.hover).press(p.pressed).focus_default(p)
        .child(text(title).font(font).color(p.muted).truncate().shrink().min_w(0.0))
        .child(rune::el::text_fmt(format_args!("+{additions}")).dir(rune::Direction::Ltr).font(font).color(p.success))
        .child(rune::el::text_fmt(format_args!("−{deletions}")).dir(rune::Direction::Ltr).font(font).color(p.danger))
        .on_press(move |s: &mut S, tx: &mut Tx| s.open_answer_diff(&session, &answer, key, tx))
}

pub(crate) fn answer_row<S: TimelineHost>(
    p: &Pal, session: &str, answer: &str, summary: Option<Summary>, pt: f32,
) -> El {
    let Some(summary) = summary else { return col() };
    row().key("session-turn-diffs").w_full().pt(pt).child(answer_button::<S>(p, session, answer, summary))
}
