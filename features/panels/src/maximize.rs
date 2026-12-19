//! Transient presentation of the existing panes. Never change stored visibility,
//! divider positions, tab ownership or compact preferences to fill the window.

use crate::SessionPane;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Maximized {
    Chat,
    Pane(SessionPane),
}

impl Maximized {
    // The outer side card can own focus even when only the lower split is drawn.
    // Use the layout in packages/desktop/features/panels/src/view/region.rs.
    pub fn resolve_pane(host: &dyn crate::PanelsHost, pane: SessionPane) -> SessionPane {
        if pane != SessionPane::Bottom
            && let Some(reg) = crate::resolve_side_region(host)
            && let [only] = crate::view::visible_side_panes(host, &reg)
        {
            return *only;
        }
        pane
    }

    pub fn side(self) -> Option<SessionPane> {
        match self {
            Self::Pane(pane @ (SessionPane::Side | SessionPane::Split)) => Some(pane),
            _ => None,
        }
    }

    pub fn shows(self, pane: SessionPane) -> bool {
        self == Self::Pane(pane)
    }
}

pub(crate) fn split_child(
    host: &dyn crate::PanelsHost,
    child: rune::El,
    index: usize,
    split_h: f32,
) -> rune::El {
    let Some(full) = host.maximized().and_then(Maximized::side) else {
        return child;
    };
    if (index == 0) == (full == SessionPane::Side) {
        return child;
    }
    let hidden = child.inert().a11y_hidden().opacity(0.0);
    if index == 0 {
        hidden.pin(Some(0.0), Some(0.0), Some(0.0), Some(split_h))
    } else {
        hidden.pin(Some(0.0), None, Some(0.0), Some(0.0))
    }
}
