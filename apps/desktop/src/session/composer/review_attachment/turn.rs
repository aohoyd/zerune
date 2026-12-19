//! Like packages/desktop/features/annotations/src/quote/mod.rs, keep the selected
//! bytes and their source on the draft. A turn may expire before submission.
use crate::{
    App,
    code_view::notes::LineRange,
    plugin_host::services::comments::reviews::local::{MAX_EXCERPT, MAX_LINES},
    quote::QuoteHost,
    review::turns::{File, Pin},
};
use opencode_kit::model::Quote;
use rune_kit::diff::Side;
use serde_json::json;

pub(crate) enum Error {
    Missing,
    TooLong,
    Mixed,
}

// The engine requests one full-context hunk. Read the original bytes because
// the viewer folds context, strips ANSI escapes and normalizes line endings.
fn excerpt(patch: &str, side: Side, first: u32, last: u32) -> Result<String, Error> {
    if first == 0 {
        return Err(Error::Missing);
    }
    if last - first >= MAX_LINES {
        return Err(Error::TooLong);
    }
    let mut lines = patch.split_inclusive('\n');
    let header = lines
        .find(|l| l.starts_with("@@ -"))
        .ok_or(Error::Missing)?;
    let prefix = if side == Side::Old { '-' } else { '+' };
    let start = header
        .split_ascii_whitespace()
        .find_map(|part| part.strip_prefix(prefix))
        .and_then(|coord| coord.split(',').next());
    if start != Some("1") {
        return Err(Error::Missing);
    }
    let mut number = 1;
    let mut text = String::new();
    for row in lines {
        let line = match (row.as_bytes()[0], side) {
            (b' ', _) | (b'-', Side::Old) | (b'+', Side::New) => &row[1..],
            (b'\n', _) => row, // Git's diff.suppressBlankEmpty
            (b'+' | b'-' | b'\\', _) => continue,
            _ => return Err(Error::Missing),
        };
        if number >= first {
            let line = if number == last {
                line.strip_suffix("\r\n")
                    .or_else(|| line.strip_suffix('\n'))
                    .unwrap_or(line)
            } else {
                line
            };
            if text.len() + line.len() > MAX_EXCERPT {
                return Err(Error::TooLong);
            }
            text.push_str(line);
            if number == last {
                return Ok(text);
            }
        }
        number += 1;
    }
    Err(Error::Missing)
}

pub(crate) fn capture(pin: &Pin, file: &File, range: LineRange) -> Result<Quote, Error> {
    if range.crosses_sides() {
        return Err(Error::Mixed);
    }
    let (first, last) = range.ordered();
    let side = range.anchor_side();
    let patch = file.patch.as_deref().ok_or(Error::Missing)?;
    let text = excerpt(patch, side, first, last)?;
    let (path, side, sign) = match side {
        Side::Old => (file.old_path.as_deref().ok_or(Error::Missing)?, "old", "−"),
        Side::New => (file.file.as_ref(), "new", "+"),
    };
    let seq = pin.summary.seq;
    let clean = path.replace(['\n', '\r'], " ");
    let lines = if first == last {
        first.to_string()
    } else {
        format!("{first}-{last}")
    };
    let label = format!(
        "#{seq} · {sign}{}:{lines}",
        opencode_kit::path::basename(&clean)
    );
    let subject = format!("saved chat turn #{seq}, {side} side of {clean}:{lines}");
    let mut source = opencode_kit::quote::source(&label, "file", &subject);
    source["turnReview"] = json!({
        "owner": pin.scope.owner, "session": pin.scope.session, "seq": seq,
        "path": path, "side": side, "first": first, "last": last,
    });
    Ok(Quote {
        text,
        source: Some(source),
        comment: None,
    })
}

pub(crate) fn attach(s: &mut App, quote: Result<Quote, Error>, tx: &mut rune::Tx) {
    let Some(key) = crate::restore::RestoreHost::route(s).draft_key() else {
        return;
    };
    if !s.composer_holds(&key) || s.quote_session().is_none() || s.opening.is_some() {
        return;
    }
    let quote = match quote {
        Ok(q) => q,
        Err(error) => {
            let reason = match error {
                Error::Missing => opencode_i18n::t!("rune.review.turn.unavailable"),
                Error::TooLong => opencode_i18n::t!("session.quote.tooLong"),
                Error::Mixed => opencode_i18n::t!("rune.review.turn.oneSide"),
            };
            crate::status_toast::fail(s, opencode_i18n::t!("rune.review.turn.title"), reason);
            return;
        }
    };
    if s.quotes()
        .items
        .iter()
        .filter_map(|item| item.quote())
        .any(|q| q.source == quote.source && q.text == quote.text)
    {
        return;
    }
    s.quotes_mut().push(quote);
    crate::plugin_host::services::composer_state::on_composer_edit(s);
    tx.instant();
}
