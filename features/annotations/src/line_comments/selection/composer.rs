//! Keep the native release delay from packages/desktop/features/annotations/src/line_comments/host.rs.
//! Opening a range-only editor here would lose partial lines and the selected side of a split diff.

use std::{cell::RefCell, rc::Rc};

use opencode_ui::compact_comment::selection as ui;
use rune::{Cx, El, TextMark, TextSelection, Tx};
use rune_kit::diff::Side;
use session_view::palette::Pal;

use super::{Event, LineCommentsHost, Offer, Range, Spot, dispatch};
use crate::quote::{self, comment::{Anchor, Bounds}};
use crate::selection_composer::{self, Capture, Kind, Owner, Source};

pub(super) enum Payload {
    RangeOnly,
    TooLong,
    Text(Box<Snapshot>),
}

pub(super) struct Snapshot {
    text: String,
    lines: Option<Box<str>>,
    marks: Vec<TextMark>,
    anchor: RefCell<Option<Anchor>>,
}

impl Offer {
    pub(crate) fn new(
        host: &dyn LineCommentsHost, spot: Spot, range: Range, viewer: &str, backward: bool, raw: Option<&TextSelection>,
    ) -> Self {
        let payload = match raw {
            None => Payload::RangeOnly,
            Some(sel) if sel.truncated() || quote::exceeds_max_len(sel.text()) => Payload::TooLong,
            Some(sel) => Payload::Text(Box::new(Snapshot {
                text: sel.text().to_owned(),
                lines: host.selection_lines(&spot, range),
                marks: sel.texts().iter().filter(|t| t.is_selected()).map(|t| t.mark()).collect(),
                anchor: RefCell::default(),
            })),
        };
        Self { spot, range, viewer: viewer.to_owned(), backward, payload }
    }

    pub(crate) fn selection_bytes(&self) -> usize {
        let Payload::Text(snapshot) = &self.payload else { return 0 };
        size_of::<Snapshot>() + snapshot.text.capacity()
            + snapshot.lines.as_deref().map_or(0, str::len)
            + snapshot.marks.capacity() * size_of::<TextMark>()
            + snapshot.marks.iter().map(|m| m.path().len() + m.text().len()).sum::<usize>()
            + snapshot.anchor.borrow().as_ref().map_or(0, |a| {
                self.viewer.len() + a.path.capacity() + a.rects.capacity() * size_of::<[f32; 4]>()
            })
    }
}

pub(crate) fn edit_selected(host: &mut dyn LineCommentsHost, spot: &Spot, side: Option<Side>, line: u32, tx: &mut Tx) -> bool {
    let Some(offer) = host.line_comments_untracked().selection.shown() else { return false };
    if &offer.spot != spot || !offer.range.contains(line, side) || !matches!(offer.payload, Payload::Text(_)) {
        return false;
    }
    activate(host, ui::Action::Edit, tx)
}

fn activate(host: &mut dyn LineCommentsHost, input: ui::Action, tx: &mut Tx) -> bool {
    let Some(offer) = host.line_comments_untracked().selection.shown() else { return false };
    let Payload::Text(snapshot) = &offer.payload else { return false };
    let spot = &offer.spot;
    if !host.spot_on_active_server(spot) || host.quote_session() != Some(&spot.session)
        || !selection_composer::can_offer(host)
    {
        return false;
    }
    let Some(server) = host.selection_server() else { return false };
    let capture = Capture {
        owner: Owner { server: server.clone(), session: spot.session.clone() },
        source: Source::File {
            path: spot.path.clone(), range: offer.range, surface: spot.surface, lines: snapshot.lines.clone(),
        },
        text: snapshot.text.clone(),
        marks: snapshot.marks.clone(),
        anchor: snapshot.anchor.borrow().clone(),
    };
    if !selection_composer::activate(host, capture, false, input, tx) { return false; }
    dispatch(host, Event::Clear, tx);
    true
}

fn row_key(mark: &TextMark) -> Option<&str> {
    mark.path().rsplit('/').find(|k| {
        k.starts_with("nr:d:") || k.strip_prefix("cl").or_else(|| k.strip_prefix("df"))
            .is_some_and(|tail| tail.starts_with(|c: char| c.is_ascii_digit()))
    })
}

pub(super) fn toolbar<H: LineCommentsHost + 'static>(s: &H, p: &Pal, cx: &Cx<H>, offer: &Offer) -> Option<El> {
    if !selection_composer::can_offer(s) { return None; }
    let pane = cx.window_layout(&offer.viewer)?;
    let rects = cx.selection_rects();
    let short = (rects.first()?[1] - rects.last()?[1]).abs() < 0.5;
    let preferred = if short || offer.backward { ui::Side::Above } else { ui::Side::Below };
    let layout = selection_composer::placement(cx, pane, &rects, preferred, None)?;
    let phase = match &offer.payload {
        Payload::RangeOnly => return None,
        Payload::TooLong => ui::Phase::TooLong,
        Payload::Text(snapshot) => {
            if snapshot.text.trim().is_empty() { return None; }
            // Either endpoint can already be outside the mounted rows after a long drag.
            *snapshot.anchor.borrow_mut() = [snapshot.marks.first(), snapshot.marks.last()]
                .into_iter().flatten().filter_map(row_key).find_map(|key| {
                    let at = cx.window_layout_in(&offer.viewer, key)?;
                    Some(Anchor {
                        bounds: Bounds::Element(offer.viewer.clone()), path: key.to_owned(),
                        rects: rects.iter().map(|r| [r[0] - at[0], r[1] - at[1], r[2], r[3]]).collect(),
                        short, backward: offer.backward,
                    })
                });
            ui::Phase::Offer
        }
    };
    let cfg = ui::Row {
        phase, delivery: s.selection_delivery(Kind::File),
        spellcheck: s.spellcheck(), source: "",
    };
    let action = Rc::new(|host: &mut H, input, tx: &mut Tx| { activate(host, input, tx); });
    let size = cx.layout_size(ui::KEY);
    Some(ui::row(p, layout, cfg, action, |el, _| el, None)
        .on_any_press(move |host: &mut H, _, at, tx| {
            if selection_composer::outside(size, at) { dispatch(host, Event::Clear, tx); }
        }))
}
