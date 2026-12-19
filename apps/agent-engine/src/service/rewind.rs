use super::{Manager, Turn};
use anyhow::Result;
use serde_json::{Value, json};

impl Manager {
    pub(super) fn rewind(&mut self, session: &str, boundary: Option<&str>) -> Result<Value> {
        let result = self.store.rewind(session, boundary)?;
        if boundary.is_some() {
            self.stop_pending(session)?;
            if let Some(run) = self.live.remove(session) {
                run.cancel.cancel();
                if !matches!(run.state, Turn::Settled(_)) {
                    let seq = self.store.append(session, &run.message, &json!({"type":"done","status":"interrupted"}), None)?;
                    self.abandon_review(session, seq);
                }
                self.store.close_children(Some(session))?;
            }
        }
        Ok(result)
    }
}
