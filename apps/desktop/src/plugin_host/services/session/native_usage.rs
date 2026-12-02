//! Native harness usage fields in the plugin session snapshot.

use std::hash::{Hash, Hasher};

use rune_psychoscript::Record;
use opencode_kit::model::SessionInfo;

use super::record;
use crate::App;
use crate::session::agents::usage::{self, Window};

struct Usage<'a> {
    tokens: Option<u64>,
    window: Option<u64>,
    allowances: &'a [Window],
}

fn read<'a>(app: &'a App, info: &SessionInfo) -> Option<Usage<'a>> {
    let allowances = usage::windows(app, info)?;
    let context = &info.metadata["runeAgentContext"];
    let (tokens, window) = (context["tokens"].as_u64(), context["window"].as_u64());
    Some(Usage {
        tokens,
        window,
        allowances,
    })
}

pub(super) fn hash(app: &App, info: &SessionInfo, h: &mut impl Hasher) {
    if let Some(usage) = read(app, info) {
        (usage.tokens, usage.window).hash(h);
        usage.allowances.len().hash(h);
        for window in usage.allowances {
            (&window.label, window.used.to_bits()).hash(h);
        }
    }
}

pub(super) fn write(s: &mut Record<'_, '_>, app: &App, info: &SessionInfo) {
    let Some(usage) = read(app, info) else { return };
    if let Some(tokens) = usage.tokens { s.num("contextTokens", tokens as f64); }
    if let Some(window) = usage.window { s.num("contextWindow", window as f64); }
    let ctx = s.ctx();
    let mut rows = Vec::with_capacity(usage.allowances.len());
    for window in usage.allowances {
        let row = record(ctx, 2, |r| {
            r.str("label", &window.label);
            r.num("used", window.used);
        });
        rows.push(row);
    }
    let allowances = ctx.new_array_from(&rows);
    s.val("allowances", allowances);
}
