//! Durable queue for external harnesses. Stop parks a session through the end of its
//! turn, including follow-ups accepted while the harness is still stopping.
use super::Store;

#[derive(Clone, Copy, PartialEq)]
enum QueueState {
    Ready,
    Parked,
}

pub(crate) enum Event<'a> {
    Stop,
    Resume(&'a str),
    Begin,
}

enum Effect {
    None,
    Park,
    Release,
}

impl QueueState {
    fn step(&mut self, event: Event<'_>, head: Option<&str>) -> Effect {
        match (*self, event) {
            (Self::Ready, Event::Stop) => {
                *self = Self::Parked;
                Effect::Park
            }
            (Self::Parked, Event::Resume(message)) if head == Some(message) => {
                *self = Self::Ready;
                Effect::Release
            }
            (Self::Parked, Event::Begin) if head.is_none() => {
                *self = Self::Ready;
                Effect::Release
            }
            _ => Effect::None,
        }
    }
}
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};

impl Store {
    pub fn queue_prompt(&self, session: &str, message: &str, body: &str) -> Result<()> {
        self.0.execute("INSERT INTO queued_prompts(session,message,body) VALUES(?,?,?) ON CONFLICT(session,message) DO NOTHING", params![session,message,body])?;
        Ok(())
    }

    pub fn has_queued_prompt(&self, session: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM queued_prompts WHERE session=?)",
            [session],
            |row| row.get(0),
        )?)
    }

    pub fn queue_event(&self, session: &str, event: Event<'_>) -> Result<()> {
        // Only the manager changes queues. A resume click names the displayed head so
        // a stale action from another window cannot release its replacement.
        let (parked, head): (bool, Option<String>) = self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM parked_queues WHERE session=?1),
                (SELECT message FROM queued_prompts WHERE session=?1 ORDER BY rowid LIMIT 1)",
            [session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut state = if parked {
            QueueState::Parked
        } else {
            QueueState::Ready
        };
        match state.step(event, head.as_deref()) {
            Effect::None => {}
            Effect::Park => {
                self.0.execute(
                    "INSERT INTO parked_queues SELECT id FROM live_sessions WHERE id=?",
                    [session],
                )?;
            }
            Effect::Release => {
                self.0
                    .execute("DELETE FROM parked_queues WHERE session=?", [session])?;
            }
        }
        Ok(())
    }

    pub fn queued_heads(&self) -> Result<Vec<(String, String)>> {
        let mut query = self.0.prepare("SELECT session,message FROM queued_prompts WHERE rowid IN
            (SELECT MIN(rowid) FROM queued_prompts WHERE session NOT IN (SELECT session FROM parked_queues)
            AND (SELECT json_extract(body,'$.boundary') FROM events WHERE session=queued_prompts.session
                 AND json_extract(body,'$.type')='rewind' ORDER BY seq DESC LIMIT 1) IS NULL GROUP BY session) ORDER BY rowid")?;
        Ok(query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn queued_body(&self, session: &str, message: &str) -> Result<String> {
        Ok(self.0.query_row(
            "SELECT body FROM queued_prompts WHERE session=? AND message=?",
            params![session, message],
            |row| row.get(0),
        )?)
    }

    pub fn dequeue_prompt(&self, session: &str, message: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM queued_prompts WHERE session=? AND message=?",
            params![session, message],
        )?;
        Ok(())
    }

    pub fn changed_queue(
        &self,
        previous: &mut Option<Vec<(String, String, bool)>>,
    ) -> Result<Option<Vec<Value>>> {
        // Both reads use the same WAL snapshot. A concurrent Stop or Send cannot
        // pair a new display with an old key and leave a window showing stale rows.
        let tx = self.0.unchecked_transaction()?;
        let mut stmt = tx.prepare("SELECT q.session,q.message,p.session IS NOT NULL FROM queued_prompts q LEFT JOIN parked_queues p USING(session) ORDER BY q.rowid")?;
        let keys = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if previous.as_ref() == Some(&keys) {
            return Ok(None);
        }
        let mut stmt = tx.prepare("SELECT q.session,q.message,p.session IS NOT NULL,
            substr(coalesce(nullif(trim(json_extract(q.body,'$.text')),''), nullif(trim(json_extract(q.body,'$.extras.context')),''), json_extract(q.body,'$.extras.metadata.attachments[0].name'), 'Attachment'),1,160)
            FROM queued_prompts q LEFT JOIN parked_queues p USING(session) ORDER BY q.rowid")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(
                    json!({"session":r.get::<_,String>(0)?, "message":r.get::<_,String>(1)?,
            "parked":r.get::<_,bool>(2)?, "text":r.get::<_,String>(3)?}),
                )
            })?
            .collect::<rusqlite::Result<_>>()?;
        *previous = Some(keys);
        Ok(Some(rows))
    }
}
