use super::{Key, MAX_TURNS, Outcome, State, Store};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::path::Path;

impl Store {
    pub(crate) fn review_reader(path: &Path) -> Result<Self> {
        Ok(Self(Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?))
    }

    pub(crate) fn turn_review_revision(&self) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT revision FROM turn_review_revision WHERE id=1",
            [],
            |r| r.get(0),
        )?)
    }

    /// The journal outlives both the payload and its bounded expiry marker.
    /// Keep a detached copy after ordinary expiry, never after a committed cut.
    pub(crate) fn review_visible(&self, key: &Key, completed: i64) -> Result<bool> {
        Ok(completed < self.review_end(&key.session)?
            && self.0.query_row(
                "SELECT EXISTS(SELECT 1 FROM events WHERE session=?1 AND seq=?2)
                    AND EXISTS(SELECT 1 FROM events WHERE session=?1 AND seq=?3)",
                params![key.session, key.seq, completed],
                |r| r.get(0),
            )?)
    }

    pub(crate) fn review_expired(&self, key: &Key, project: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM turn_review_expired
             WHERE session=? AND seq=? AND project=? AND completed<?)",
            params![
                key.session,
                key.seq,
                project,
                self.review_end(&key.session)?
            ],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn turn_summaries(
        &self,
        session: &str,
        project: &str,
        pin: Option<(i64, i64)>,
    ) -> Result<Value> {
        let tx = self.0.unchecked_transaction()?;
        self.require_owned(session)?;
        let end = self.review_end(session)?;
        let pref = self.review_preference(project)?;
        // A steer can move the displayed answer to another message. Keep the
        // start and the done message separate, including during cold replay.
        let mut query = tx.prepare(
            "WITH recent AS (
                SELECT seq, completed, outcome, overlap FROM turn_reviews
                 WHERE session=?1 AND project=?2 AND seq<?3 AND completed<?3
                UNION ALL
                SELECT seq, completed, NULL, 0 FROM turn_review_expired
                 WHERE session=?1 AND project=?2 AND seq<?3 AND completed<?3
                ORDER BY completed DESC,seq DESC LIMIT ?4
             )
             SELECT t.seq, t.outcome, t.overlap, e.message, d.message, t.completed,
                    substr(coalesce(json_extract(e.body,'$.text'),
                        (SELECT json_extract(p.body,'$.text') FROM events p
                         WHERE p.session=e.session AND p.message=e.message AND json_extract(p.body,'$.type')='user'),
                        ''),1,160)
             FROM recent t JOIN events e ON e.seq=t.seq
             JOIN events d ON d.seq=t.completed AND d.session=e.session
             ORDER BY t.completed DESC,t.seq DESC")?;
        let mut rows = query.query(params![session, project, end, MAX_TURNS])?;
        let mut turns = Vec::new();
        while let Some(row) = rows.next()? {
            let outcome = match row.get::<_, Option<String>>(1)? {
                Some(json) => serde_json::from_str::<Outcome>(&json)?,
                None => Outcome::Expired,
            };
            turns.push(json!({
                "seq":row.get::<_,i64>(0)?, "outcome":outcome,"overlap":row.get::<_,bool>(2)?,
                "message":row.get_ref(3)?.as_str()?, "answer":row.get_ref(4)?.as_str()?,
                "completed":row.get::<_,i64>(5)?, "preview":row.get_ref(6)?.as_str()?
            }));
        }
        let visible = match pin {
            Some((seq, completed))
                if self.review_visible(
                    &Key {
                        session: session.into(),
                        seq,
                    },
                    completed,
                )? =>
            {
                Some(seq)
            }
            _ => None,
        };
        Ok(
            json!({"session":session,"generation":pref.generation,"project":super::project_id(project),"visible":visible,
            "enabled":pref.state==State::Enabled,"turns":turns}),
        )
    }
}
