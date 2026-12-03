use std::path::Path;

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub struct Store(Connection);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS calls (id INTEGER PRIMARY KEY AUTOINCREMENT, client TEXT NOT NULL, body TEXT NOT NULL, reply TEXT);
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY, harness TEXT NOT NULL, cwd TEXT NOT NULL,
                parent TEXT REFERENCES sessions(id), native TEXT);
            CREATE TABLE IF NOT EXISTS events (
                seq INTEGER PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id),
                message TEXT NOT NULL, body TEXT NOT NULL, at INTEGER NOT NULL DEFAULT (unixepoch('subsec')*1000));
            CREATE INDEX IF NOT EXISTS events_by_session ON events(session,seq);
            CREATE INDEX IF NOT EXISTS deleted_events ON events(session) WHERE body='{\"type\":\"deleted\"}';
            CREATE VIEW IF NOT EXISTS live_sessions AS SELECT * FROM sessions AS s WHERE NOT EXISTS
                (SELECT 1 FROM events WHERE session=s.id AND body='{\"type\":\"deleted\"}');
            CREATE UNIQUE INDEX IF NOT EXISTS prompts ON events(session,message)
                WHERE json_extract(body,'$.type')='user';",
        )?;
        // Upgrade journals created by earlier development builds.
        if !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('events') WHERE name='at')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            db.execute_batch("ALTER TABLE events ADD COLUMN at INTEGER NOT NULL DEFAULT 0")?;
        }
        Ok(Self(db))
    }

    pub fn enqueue(&self, client: &str, body: &str) -> Result<i64> {
        self.0.execute(
            "INSERT INTO calls(client,body) VALUES(?,?)",
            params![client, body],
        )?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn next_call(&self) -> Result<Option<(i64, String)>> {
        Ok(self
            .0
            .query_row(
                "SELECT id,body FROM calls WHERE reply IS NULL ORDER BY id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    pub fn replied(&self, id: i64, reply: Value) -> Result<()> {
        self.0.execute(
            "UPDATE calls SET reply=? WHERE id=?",
            params![reply.to_string(), id],
        )?;
        Ok(())
    }

    pub fn replies(&mut self, client: &str) -> Result<Vec<String>> {
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let replies = tx
            .prepare("SELECT reply FROM calls WHERE client=? AND reply IS NOT NULL AND json_extract(reply,'$.pending') IS NULL ORDER BY id")?
            .query_map([client], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        tx.execute(
            "DELETE FROM calls WHERE client=? AND reply IS NOT NULL AND json_extract(reply,'$.pending') IS NULL",
            [client],
        )?;
        tx.commit()?;
        Ok(replies)
    }

    pub fn register_opencode(&self, id: &str, cwd: &str) -> Result<()> {
        ensure!(
            !id.is_empty() && !id.starts_with("ses_rune_"),
            "invalid OpenCode parent"
        );
        self.0.execute(
            "INSERT INTO sessions(id,harness,cwd) VALUES(?,'opencode-host',?)
            ON CONFLICT(id) DO UPDATE SET cwd=excluded.cwd WHERE sessions.harness='opencode-host'",
            params![id, cwd],
        )?;
        Ok(())
    }

    pub fn parent(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT parent FROM live_sessions WHERE id=?", [id], |r| {
                r.get(0)
            })?)
    }
    pub fn updates(&self, after: i64) -> Result<Vec<(i64, Value)>> {
        let mut stmt = self.0.prepare(
            "SELECT seq,session,message,body,CAST(at AS INTEGER) FROM events WHERE seq>? ORDER BY seq LIMIT 512",
        )?;
        let rows = stmt.query_map([after], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?;
        rows.map(|r|{
            let (seq,session,message,body,at)=r?;
            Ok((seq,json!({"at":at,"seq":seq,"session":session,"message":message,"event":serde_json::from_str::<Value>(&body)?})))
        }).collect()
    }

    /// Last record each chat needs before the desktop can publish its restored turn.
    pub fn replay_ends(&self, after: i64) -> Result<std::collections::BTreeMap<String, i64>> {
        let mut query = self.0.prepare(
            "SELECT session, max(seq) FROM events WHERE seq>? GROUP BY session",
        )?;
        Ok(query.query_map([after], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn recover(&self) -> Result<()> {
        self.0.execute("INSERT INTO events(session,message,body)
            SELECT session,message,'{\"type\":\"done\",\"status\":\"interrupted\",\"error\":\"Session manager restarted\"}'
            FROM events GROUP BY session,message HAVING sum(json_extract(body,'$.type')='user')>0
            AND sum(json_extract(body,'$.type')='done')=0",[])?;
        Ok(())
    }

    pub fn create(
        &mut self,
        id: &str,
        harness: &str,
        cwd: &Path,
        parent: Option<&str>,
    ) -> Result<()> {
        ensure!(
            matches!(harness, "codex" | "claude-code" | "opencode"),
            "unknown local harness"
        );
        let cwd = cwd.canonicalize()?;
        ensure!(cwd.is_dir(), "working directory is not a directory");
        let cwd = cwd.to_str().context("working directory must be Unicode")?;
        if let Some(parent) = parent {
            let nested: bool = self.0.query_row(
                "SELECT parent IS NOT NULL FROM live_sessions WHERE id=?1",
                [parent],
                |r| r.get(0),
            )?;
            ensure!(!nested, "only top-level chats can delegate");
        }
        let tx = self.0.transaction()?;
        tx.execute(
            "INSERT INTO sessions(id,harness,cwd,parent) VALUES(?,?,?,?)",
            params![id, harness, cwd, parent],
        )?;
        tx.execute(
            "INSERT INTO events(session,message,body,at) VALUES(?,'',?,unixepoch('subsec')*1000)",
            params![
                id,
                json!({"type":"created","harness":harness,"cwd":cwd,"parent":parent}).to_string()
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn sessions(&self) -> Result<Vec<Value>> {
        let mut stmt = self
            .0
            .prepare("SELECT id,harness,cwd,parent FROM live_sessions ORDER BY id")?;
        let rows = stmt.query_map([], |r| {
            Ok(json!({
                "id":r.get::<_,String>(0)?, "harness":r.get::<_,String>(1)?,
                "cwd":r.get::<_,String>(2)?, "parent":r.get::<_,Option<String>>(3)?
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn family(&self, id: &str) -> Result<Vec<String>> {
        let mut query = self.0.prepare("WITH RECURSIVE family(id) AS (
            SELECT id FROM live_sessions WHERE id=?1 UNION SELECT s.id FROM live_sessions s JOIN family f ON s.parent=f.id
        ) SELECT id FROM family")?;
        Ok(query
            .query_map([id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_family(&mut self, ids: &[String]) -> Result<()> {
        let tx = self.0.transaction()?;
        for id in ids {
            // Publish before pruning so journal cursors always advance, including for the last chat.
            tx.execute(
                "INSERT INTO events(session,message,body) VALUES(?,'','{\"type\":\"deleted\"}')",
                [id],
            )?;
            let cursor = tx.last_insert_rowid();
            tx.execute(
                "DELETE FROM events WHERE session=? AND seq<?",
                params![id, cursor],
            )?;
            tx.execute(
                "UPDATE sessions SET native=NULL,cwd='',harness='',parent=NULL WHERE id=?",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn session(&self, id: &str) -> Result<(String, String, Option<String>)> {
        Ok(self.0.query_row(
            "SELECT harness,cwd,native FROM live_sessions WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?)
    }

    pub fn events(&self, session: &str, after: i64) -> Result<Vec<Value>> {
        let mut stmt = self.0.prepare(
            "SELECT seq,message,body,CAST(at AS INTEGER) FROM events
            WHERE session=?1 AND seq>?2 ORDER BY seq LIMIT 512",
        )?;
        let rows = stmt.query_map(params![session, after], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (seq, message, body, at) = row?;
            Ok(json!({"at":at,"seq":seq,"message":message,"event":serde_json::from_str::<Value>(&body)?}))
        })
        .collect()
    }

    pub fn sent(&self, session: &str, message: &str) -> Result<bool> {
        Ok(self
            .0
            .query_row(
                "SELECT 1 FROM events WHERE session=?1 AND message=?2 LIMIT 1",
                params![session, message],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn append(
        &mut self,
        session: &str,
        message: &str,
        body: &Value,
        native: Option<&str>,
    ) -> Result<i64> {
        let tx = self.0.transaction()?;
        if let Some(native) = native {
            tx.execute(
                "UPDATE sessions SET native=? WHERE id=?",
                params![native, session],
            )?;
        }
        tx.execute(
            "INSERT INTO events(session,message,body,at) VALUES(?,?,?,unixepoch('subsec')*1000)",
            params![session, message, serde_json::to_string(body)?],
        )?;
        let seq = tx.last_insert_rowid();
        tx.commit()?;
        Ok(seq)
    }
}
