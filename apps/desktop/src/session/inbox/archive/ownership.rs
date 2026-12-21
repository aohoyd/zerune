//! Upstream packages/desktop/apps/desktop/src/session/inbox/archive.rs archives
//! roots. Editable Zerune subchats also own a journal. Projected agents share one.
use crate::{App, subagents::SubagentsHost};
use opencode_kit::{model::SessionInfo, servers::ServerKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ChatKind {
    Root,
    EditableChild,
    Agent,
}

impl ChatKind {
    pub(crate) fn of(s: &App, server: &ServerKey, info: &SessionInfo) -> Self {
        if info.parent.is_none() {
            Self::Root
        } else if server == crate::servers::runtime::active(s) && s.editable_child(&info.id) {
            Self::EditableChild
        } else {
            Self::Agent
        }
    }

    pub(crate) fn owns_archive(self) -> bool {
        matches!(self, Self::Root | Self::EditableChild)
    }
}
