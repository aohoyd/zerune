//! Custom diffs follow packages/session-ui/src/v2/components/session-review-file-preview-v2.tsx:
//! annotations belong to the displayed file and side. The plugin owns their actions.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::App;
use crate::code_view::notes::{Handoff, LineNotes, LineRange};
use crate::view::UI_SMALL;
use opencode_ui::palette::{Pal, over};
use rune::{El, Tx, col, text};
use rune_kit::diff::Side;
use rune_psychoscript::{Data, NodeArgs, Press};

#[derive(serde::Deserialize, Hash)]
#[serde(rename_all = "camelCase")]
struct Annotation {
    id: String,
    path: String,
    side: crate::line_comments::review::Side,
    start_line: u32,
    end_line: u32,
    heading: String,
    body: String,
    severity: Option<String>,
}

struct Notes {
    document: u64,
    annotations: Vec<Annotation>,
    stamp: u64,
    press: Press,
}

pub(super) fn from_props(
    a: &NodeArgs,
    document: u64,
) -> Result<Option<Rc<dyn LineNotes<App>>>, String> {
    let Some(press) = a.press_later("onAnnotation") else {
        return Ok(None);
    };
    let annotations: Vec<Annotation> = a
        .data("annotations")
        .filter(|data| !matches!(data, Data::Map(fields) if fields.is_empty()))
        .map(|v| v.decode())
        .transpose()
        .map_err(|e| format!("ui.diffView annotations: {e}"))?
        .unwrap_or_default();
    let mut hash = DefaultHasher::new();
    annotations.hash(&mut hash);
    Ok(Some(Rc::new(Notes {
        document,
        annotations,
        stamp: hash.finish(),
        press,
    })))
}

impl Annotation {
    fn matches(&self, path: &str, side: Side) -> bool {
        self.path == path
            && matches!(
                (self.side, side),
                (crate::line_comments::review::Side::Old, Side::Old)
                    | (crate::line_comments::review::Side::New, Side::New)
            )
    }
}

impl LineNotes<App> for Notes {
    fn version(&self, _: &App, _: &str) -> u64 {
        self.stamp
    }
    fn commented(&self, _: &App, path: &str, side: Side, line: u32) -> bool {
        self.annotations
            .iter()
            .any(|a| a.matches(path, side) && (a.start_line..=a.end_line).contains(&line))
    }
    fn annotations(&self, _: &App, p: &Pal, path: &str, side: Side, line: u32) -> Vec<El> {
        self.annotations
            .iter()
            .filter(|a| a.matches(path, side) && a.end_line == line)
            .map(|a| {
                let ink = match a.severity.as_deref() {
                    Some("critical") => p.danger,
                    Some("warning") => p.warning,
                    Some("info") => p.info,
                    _ => p.muted,
                };
                let card = col()
                    .key(format!("review-note-{}", a.id))
                    .w_full()
                    .gap(4.0)
                    .px(8.0)
                    .py(8.0)
                    .radius(6.0)
                    .fill(over(p.layer1, ink, 0.08))
                    .hover(p.hover)
                    .child(
                        text(a.heading.clone())
                            .font(UI_SMALL)
                            .color(ink)
                            .wrap_anywhere(),
                    )
                    .child(
                        text(a.body.clone())
                            .font(UI_SMALL)
                            .color(p.text)
                            .wrap_anywhere(),
                    );
                self.press
                    .attach(card, vec![("value", Data::String(a.id.clone()))])
            })
            .collect()
    }
    fn plus(&self, s: &mut App, path: &str, side: Option<Side>, line: u32, tx: &mut Tx) {
        let side = side.unwrap_or(Side::New);
        let selected = s
            .kernel
            .slots
            .get(&super::CUSTOM_DIFFS)
            .entries
            .get(&self.document)
            .and_then(|e| {
                e.diffs
                    .selection()
                    .filter(|r| e.diffs.file_index(path) == Some(r.file))
            })
            .filter(|r| r.start.side == side && r.end.side == side)
            .map(crate::code_view::notes::diff_range)
            .filter(|r| r.contains(line, Some(side)))
            .unwrap_or(LineRange::line(line, Some(side)));
        let (start, end) = selected.ordered();
        self.press.run(
            s,
            tx,
            vec![
                ("path", Data::String(path.into())),
                (
                    "side",
                    Data::String(if side == Side::Old { "old" } else { "new" }.into()),
                ),
                ("first", Data::Integer(start.into())),
                ("last", Data::Integer(end.into())),
            ],
        );
    }
    fn handoff(&self, _: &mut App, _: &str, _: Handoff, _: &mut Tx) {}
    fn text_selection(
        &self,
        _: &mut App,
        _: &str,
        _: bool,
        _: Option<(&str, LineRange, bool)>,
        _: &mut Tx,
    ) {
    }
    fn plus_quiet(&self, _: &App) -> bool {
        false
    }
    fn pointer_moved(&self, _: &mut App, tx: &mut Tx) {
        tx.live_only();
    }
}
