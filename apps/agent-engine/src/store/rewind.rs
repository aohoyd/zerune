//! Journal counterpart of packages/app/src/session/revert.ts. Staging keeps the tail
//! available for Undo. The replacement user message commits the cut in its transaction.
use super::Store;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

impl Store {
    pub fn rewind(&mut self, session: &str, boundary: Option<&str>) -> Result<Value> {
        self.require_owned(session)?;
        ensure!(self.parent(session)?.is_none(), "cannot rewind a child session");
        let tx = self.0.transaction()?;
        if let Some(message) = boundary {
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE session=? AND message=? AND json_extract(body,'$.type')='user')",
                params![session,message], |row| row.get(0))?;
            ensure!(exists, "message is no longer in this chat");
        }
        let event = json!({"type":"rewind","boundary":boundary});
        tx.execute("INSERT INTO events(session,message,body) VALUES(?,'',?)", params![session,event.to_string()])?;
        tx.commit()?;
        Ok(Value::Null)
    }

    pub fn boundary(&self, session: &str) -> Result<Option<String>> {
        Ok(self.0.query_row("SELECT json_extract(body,'$.boundary') FROM events WHERE session=? AND json_extract(body,'$.type')='rewind' ORDER BY seq DESC LIMIT 1",
            [session], |row| row.get(0)).optional()?.flatten())
    }
}

pub(super) fn prompt_seq(db: &Connection, session: &str, message: &str) -> Result<i64> {
    Ok(db.query_row("SELECT seq FROM events WHERE session=? AND message=? AND json_extract(body,'$.type')='user'",
        params![session,message], |row| row.get(0))?)
}

pub(super) fn commit(tx: &Transaction<'_>, session: &str, message: &str) -> Result<()> {
    let seq = prompt_seq(tx, session, message)?;
    super::turn_review::rewind(tx, session, seq)?;
    let event = json!({"type":"rewind","committed":message});
    tx.execute("INSERT INTO events(session,message,body) VALUES(?,'',?)", params![session,event.to_string()])?;
    tx.execute("DELETE FROM events WHERE session=? AND seq>=? AND message!=''", params![session,seq])?;
    tx.execute("DELETE FROM queued_prompts WHERE session=?", [session])?;
    tx.execute("DELETE FROM parked_queues WHERE session=?", [session])?;
    tx.execute("UPDATE sessions SET native=NULL WHERE id=?", [session])?;
    Ok(())
}
