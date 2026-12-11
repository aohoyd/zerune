use super::{Manager, Turn};
use anyhow::Result;
use serde_json::{Value, json};

impl Manager {
    pub(super) fn rewind(&mut self, session: &str, boundary: Option<&str>) -> Result<Value> {
        let result = self.store.rewind(session, boundary)?;
        if boundary.is_some() {
            if let Some(run) = self.live.remove(session) {
                run.cancel.cancel();
                if !matches!(run.state, Turn::Settled(_)) {
                    self.store.append(session, &run.message, &json!({"type":"done","status":"interrupted"}), None)?;
                }
                self.store.close_children(Some(session))?;
            }
        }
        Ok(result)
    }
}
