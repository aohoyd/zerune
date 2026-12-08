//! Request number badges use Zeron’s ui/ds/badge.luau and ui/assets/icons/ui.

use rune::{Color, Icon};

pub static OPEN: Icon = Icon {
    name: "project-pull-request",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M6 8.5v7M18 15.5V8.25a2 2 0 0 0-2-2h-3.5m2.25-2.25L12.5 6.25l2.25 2.25"/><circle cx="6" cy="6.25" r="2.25"/><circle cx="6" cy="17.75" r="2.25"/><circle cx="18" cy="17.75" r="2.25"/></g>"#,
};
pub static DRAFT: Icon = Icon {
    name: "project-pull-request-draft",
    view: 24.0,
    body: r#"<g fill="none"><path d="M6 7.25v9.5M18 13v3.75" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><circle cx="6" cy="5" r="2.25" stroke="currentColor" stroke-width="1.5"/><circle cx="6" cy="19" r="2.25" stroke="currentColor" stroke-width="1.5"/><circle cx="18" cy="19" r="2.25" stroke="currentColor" stroke-width="1.5"/><circle cx="18" cy="5" r="1" fill="currentColor"/><circle cx="18" cy="9" r="1" fill="currentColor"/></g>"#,
};
pub fn background(ink: Color) -> Color {
    ink.alpha(0.12)
}
