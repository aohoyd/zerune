use super::{App, REVIEW, REVIEW_KEY, Tx};

use super::{ReviewHost, branch};

impl App {
    pub(super) fn supports_checkout_review(&self, sid: &str) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::servers::runtime::{active, session_server_key};
            session_server_key(self, sid).is_some_and(|key| &key == active(self))
                && ReviewHost::live_server(self).is_some_and(branch::supported)
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = sid;
            false
        }
    }

    pub(super) fn route_local_review(&mut self, sid: &str, path: &str, clear: bool) -> bool {
        use rune_psychoscript::Data;
        if self.active_session_id() != Some(sid) {
            return false;
        }
        let Some(plugin) = self.plugins.find("review") else { return false };
        crate::plugin_host::fire_named(
            self,
            plugin,
            "Diff.RevealLocal",
            Data::List(vec![Data::String(sid.into()), Data::String(path.into()), Data::Bool(clear)]),
        )
    }

    /// Keep a reader in the same comparison across the mobile Changes tab and the side pane.
    pub(crate) fn transfer_continuous_review(&mut self, narrow: bool, tx: &mut Tx) {
        let Some(sid) = self.active_session_id().map(str::to_owned) else { return };
        if self.settings_open()
            || !self.kernel.slots.get(&REVIEW).sessions.get(&sid).is_some_and(|sr| sr.git.continuous())
        {
            return;
        }
        let wide_review = self.side_stored_open()
            && self.resolve_side_region().is_some_and(|r| r.active.as_deref() == Some(REVIEW_KEY));
        if narrow && wide_review {
            self.select_narrow_view(&sid, REVIEW_KEY, tx);
        } else if !narrow && self.narrow_view() == REVIEW_KEY && !wide_review {
            self.show_review(&sid, tx);
        }
    }
}
