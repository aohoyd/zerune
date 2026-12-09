use super::{Command, Envelope, Manager};
use anyhow::{Result, ensure};
use serde_json::Value;
use tokio::sync::mpsc::OwnedPermit;
use zeron_harness::SteerMessage;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Delivery {
    Normal,
    Steer,
}

impl Manager {
    pub(super) fn steer_queued(&mut self, session: &str, message: &str) -> Result<Value> {
        let body = self.store.queued_body(session, message)?;
        let queued: Envelope = serde_json::from_str(&body)?;
        ensure!(
            matches!(&queued.command, Command::Send { session: s, message: m, .. } if s == session && m == message),
            "invalid queued prompt"
        );
        let result = self.deliver(queued.command, Delivery::Steer)?;
        self.store.dequeue_prompt(session, message)?;
        Ok(result)
    }

    pub(super) fn reserve_steer(
        &self,
        session: &str,
        reuse: Option<bool>,
    ) -> Result<Option<OwnedPermit<SteerMessage>>> {
        if !self.busy(session) {
            return Ok(None);
        }
        ensure!(
            reuse.is_some(),
            "queued prompt requires a different harness configuration"
        );
        let sender = self.live[session].steering.clone();
        let permit = sender
            .try_reserve_owned()
            .map_err(|_| anyhow::anyhow!("harness cannot accept a steer right now"))?;
        Ok(Some(permit))
    }
}
