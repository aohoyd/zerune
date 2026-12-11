use super::{Command, Envelope, Manager};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tokio::sync::mpsc::OwnedPermit;
use zeron_harness::SteerMessage;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Delivery {
    Normal,
    Steer,
}

impl Manager {
    pub(super) fn dispatch_queue(&mut self) -> Result<()> {
        // A follow-up waits for the current turn (packages/app/src/composer/model.ts).
        // Keep the entire wire request so attachments and command invocations survive a restart.
        for (session, message) in self.store.queued_heads()? {
            if self.busy(&session) { continue; }
            let body = self.store.queued_body(&session, &message)?;
            let envelope: Envelope = serde_json::from_str(&body)?;
            if let Err(error) = self.command(envelope.command) {
                let wire: Value = serde_json::from_str(&body)?;
                if !self.store.sent(&session, &message)? {
                    self.store.append(&session, &message, &json!({"type":"user","text":wire["text"],"metadata":wire["extras"]["metadata"]}), None)?;
                }
                self.store.append(&session, &message, &json!({"type":"done","status":"errored","error":error.to_string()}), None)?;
            }
            self.store.dequeue_prompt(&session, &message)?;
        }

        Ok(())
    }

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
