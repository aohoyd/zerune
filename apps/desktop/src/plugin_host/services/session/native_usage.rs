//! Native harness usage fields in the plugin session snapshot.

use std::hash::{Hash, Hasher};

use opencode_plugin_spec as spec;
use opencode_kit::model::SessionInfo;

use crate::App;
use crate::session::agents::usage::{self, Window};

struct Usage<'a> {
    tokens: Option<u64>,
    window: Option<u64>,
    allowances: &'a [Window],
}

fn read<'a>(app: &'a App, info: &SessionInfo) -> Option<Usage<'a>> {
    let allowances = usage::windows(app, info)?;
    let (tokens, window) = usage::context(info);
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

pub(super) fn write(s: &mut spec::Session, app: &App, info: &SessionInfo) {
    let Some(usage) = read(app, info) else { return };
    s.context_tokens = usage.tokens.map(|n| n as f64);
    s.context_window = usage.window.map(|n| n as f64);
    s.allowances = Some(usage.allowances.iter().map(|w| {
        let mut row = spec::AllowanceWindow::default();
        row.label = w.label.clone();
        row.used = w.used;
        row
    }).collect());
}
