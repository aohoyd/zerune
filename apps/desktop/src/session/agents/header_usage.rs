use super::{ContextUsage, colored_circle, plugin_message};
use crate::{App, session::agents::usage};
use opencode_kit::model::SessionInfo;
use rune::El;
use session_view::palette::Pal;

pub(super) fn context(app: &App, info: &SessionInfo, mut metrics: ContextUsage) -> ContextUsage {
    if usage::windows(app, info).is_some() {
        let (tokens, window) = usage::context(info);
        if let Some(total) = tokens.or_else(|| metrics.reading.total()) {
            let percent = window.filter(|limit| *limit > 0)
                .map(|limit| (total as f64 / limit as f64 * 100.0).round().clamp(0.0, 100.0) as u32);
            metrics.reading = super::MeterReading::Measured { total, percent };
        }
        metrics.show_cost = false;
    }
    metrics
}

pub(super) fn allowance(app: &App, p: &Pal, info: &SessionInfo, lang: &str) -> Option<(String, El)> {
    let windows = usage::windows(app, info)?;
    let used = windows.iter().find(|w| w.label == "Week").map(|w| w.used);
    let remaining = match used {
        Some(n) => {
            let percent = if n > 99.5 && n < 100.0 { "<1".into() } else { format!("{:.0}", (100.0 - n).round()) };
            plugin_message(app, "context", lang, "usage.remaining", "{{percent}}% left").replace("{{percent}}", &percent)
        }
        None => plugin_message(app, "context", lang, "usage.unavailable", "Usage unavailable").into_owned(),
    };
    let week = plugin_message(app, "context", lang, "usage.week", "Week");
    let used = used.unwrap_or_default();
    let color = if used >= 95.0 { p.danger } else if used >= 80.0 { p.warning } else { p.accent };
    Some((format!("{week} {remaining}"), colored_circle(p.q.layer4, color, used.round() as u32)))
}
