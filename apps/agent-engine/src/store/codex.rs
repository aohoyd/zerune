//! Keep native turn identities private to the journal. Deleting a user event
//! (including a committed rewind) also removes its mapping.
use super::Store;
use crate::{codex_history::Open, codex_images::Input};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};
use std::path::Path;

pub(super) fn copy_turns(
    tx: &Transaction<'_>,
    source: &str,
    destination: &str,
    end: Option<i64>,
) -> Result<()> {
    // A steer shares the preceding turn. Forking through that turn would also
    // include the excluded message. Keep the local snapshot for this cut.
    tx.execute(
        "INSERT INTO codex_turns(seq,thread,turn,kind)
         SELECT dst.seq,t.thread,t.turn,t.kind FROM events src
         JOIN codex_turns t ON t.seq=src.seq
         JOIN sessions owner ON owner.id=src.session AND (owner.native IS NULL OR owner.native=t.thread)
         JOIN events dst ON dst.session=?1 AND dst.message=?1 || '_' || src.message
            AND json_extract(dst.body,'$.type')='user'
         WHERE src.session=?2 AND (?3 IS NULL OR src.seq<?3)
         AND NOT EXISTS (SELECT 1 FROM codex_turns WHERE seq=?3 AND kind='steer')",
        params![destination, source, end],
    )?;
    Ok(())
}

impl Store {
    pub fn codex_open(
        &self,
        session: &str,
        native: Option<&str>,
        boundary: Option<&str>,
    ) -> Result<Option<Open>> {
        // Only the owning session may revert a thread. A fork has no native
        // handle until its own first send, even though its copied turns have IDs.
        if let Some(thread) = native {
            let Some(message) = boundary else {
                return Ok(None);
            };
            let turn = self
                .0
                .query_row(
                    "SELECT turn FROM events JOIN codex_turns USING(seq)
                 WHERE session=? AND message=? AND thread=? AND kind='start'
                 AND json_extract(body,'$.type')='user'",
                    params![session, message, thread],
                    |r| r.get(0),
                )
                .optional()?;
            return Ok(Some(match turn {
                Some(before) => Open::Revert {
                    thread: thread.to_owned(),
                    before,
                },
                None => Open::Replay,
            }));
        }
        if boundary.is_some() || self.needs_seed(session)? {
            // Pin even a full fork to the last copied prompt. The source can
            // keep running between opening the fork and sending its first turn.
            let anchor = self
                .0
                .query_row(
                    "SELECT thread,turn FROM codex_turns WHERE seq=(
                    SELECT seq FROM events WHERE session=?1 AND json_extract(body,'$.type')='user'
                    AND (?2 IS NULL OR seq<(SELECT seq FROM events WHERE session=?1 AND message=?2
                         AND json_extract(body,'$.type')='user'))
                    ORDER BY seq DESC LIMIT 1)
                 AND EXISTS (SELECT 1 FROM events e WHERE e.session=?1 AND e.seq>codex_turns.seq
                    AND e.message=(SELECT message FROM events WHERE seq=codex_turns.seq)
                    AND json_extract(e.body,'$.type')='done')
                 AND NOT EXISTS (SELECT 1 FROM events JOIN codex_turns USING(seq)
                    WHERE session=?1 AND message=?2 AND kind='steer')",
                    params![session, boundary],
                    |r| {
                        Ok(Open::Fork {
                            thread: r.get(0)?,
                            last: r.get(1)?,
                        })
                    },
                )
                .optional()?;
            return Ok(Some(anchor.unwrap_or(Open::Replay)));
        }
        Ok(None)
    }

    pub fn adapter(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self(db))
    }

    /// Consumes the one-time receipt on its originating user message, even if a later
    /// start or steer is already journaled. Historical journal bodies stay immutable.
    pub fn take_codex_input(&self, session: &str, token: &str) -> Result<Option<Input>> {
        let input = self
            .0
            .query_row(
                "UPDATE events SET image_receipt=NULL WHERE session=? AND image_receipt=?
             RETURNING seq,message,json_extract(body,'$.imageInputs')",
                params![session, token],
                |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?)),
            )
            .optional()?;
        input
            .map(|(seq, message, paths)| {
                Ok(Input {
                    seq,
                    message,
                    paths: serde_json::from_str(&paths)?,
                })
            })
            .transpose()
    }

    // A turn/start racing a still-active turn can also resolve to that same
    // turn ID. It cannot be split any more precisely than a native steer.
    pub fn record_turn(
        &self,
        session: &str,
        seq: i64,
        thread: &str,
        turn: &str,
        kind: &str,
    ) -> Result<()> {
        self.0.execute(
            "INSERT OR IGNORE INTO codex_turns(seq,thread,turn,kind)
             SELECT seq,?3,?4,CASE WHEN EXISTS(
                 SELECT 1 FROM codex_turns WHERE thread=?3 AND turn=?4 AND seq=(
                     SELECT seq FROM events WHERE session=?1 AND seq<?2
                     AND json_extract(body,'$.type')='user' ORDER BY seq DESC LIMIT 1)
             ) THEN 'steer' ELSE ?5 END FROM events WHERE session=?1 AND seq=?2
             AND json_extract(body,'$.type')='user'",
            params![session, seq, thread, turn, kind],
        )?;
        Ok(())
    }

    pub fn bind_fork(&self, session: &str, source: &str, destination: &str) -> Result<()> {
        self.0.execute(
            "UPDATE codex_turns SET thread=?3 WHERE thread=?2 AND seq IN
             (SELECT seq FROM events WHERE session=?1)",
            params![session, source, destination],
        )?;
        Ok(())
    }
}
