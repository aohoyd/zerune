pub(crate) mod excerpt;
pub(crate) mod worktrees;
mod findings;
mod fork;
mod rewind;
pub(crate) mod queue;
mod lookup;
mod titles;
mod ownership;
pub(crate) mod migrate;
mod plan_review;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

pub struct Store(Connection);

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut db = Connection::open(path)?;
        let timeout = Duration::from_secs(5);
        db.busy_timeout(timeout)?;
        // Concurrent first opens can both hold a read lock while switching to WAL.
        // SQLite returns BUSY immediately when waiting would deadlock that upgrade.
        let deadline = Instant::now() + timeout;
        loop {
            match db.execute_batch("PRAGMA journal_mode=WAL") {
                Err(e) if e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
                    && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                result => {
                    result?;
                    break;
                }
            }
        }
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS worktrees (
                operation TEXT PRIMARY KEY, repo TEXT NOT NULL, source TEXT NOT NULL, base TEXT,
                key TEXT NOT NULL UNIQUE, directory TEXT NOT NULL UNIQUE, commit_id TEXT NOT NULL, phase TEXT NOT NULL, startup TEXT);
            CREATE TABLE IF NOT EXISTS calls (id INTEGER PRIMARY KEY AUTOINCREMENT, client TEXT NOT NULL, body TEXT NOT NULL, reply TEXT);
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY, harness TEXT NOT NULL, cwd TEXT NOT NULL,
                parent TEXT REFERENCES sessions(id), native TEXT);
            CREATE TABLE IF NOT EXISTS projected_sessions (
                id TEXT PRIMARY KEY, journal TEXT NOT NULL REFERENCES sessions(id), call TEXT NOT NULL,
                UNIQUE(journal,call));
            CREATE TABLE IF NOT EXISTS parked_queues (session TEXT PRIMARY KEY REFERENCES sessions(id));
            CREATE TABLE IF NOT EXISTS queued_prompts (session TEXT NOT NULL REFERENCES sessions(id), message TEXT NOT NULL, body TEXT NOT NULL, UNIQUE(session,message));
            CREATE TABLE IF NOT EXISTS review_findings (id TEXT PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id), args TEXT NOT NULL, answer TEXT, expires INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS plan_reviews (
                call TEXT PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id), path TEXT NOT NULL,
                revision TEXT NOT NULL UNIQUE, markdown TEXT NOT NULL, answer TEXT);
            CREATE UNIQUE INDEX IF NOT EXISTS pending_plan_by_session ON plan_reviews(session) WHERE answer IS NULL;
            CREATE TABLE IF NOT EXISTS events (
                seq INTEGER PRIMARY KEY, session TEXT NOT NULL REFERENCES sessions(id),
                message TEXT NOT NULL, body TEXT NOT NULL, at INTEGER NOT NULL DEFAULT (unixepoch('subsec')*1000));
            CREATE INDEX IF NOT EXISTS staged_rewinds ON events(session,seq) WHERE json_extract(body,'$.type')='rewind';
            CREATE INDEX IF NOT EXISTS events_by_session ON events(session,seq);
            CREATE INDEX IF NOT EXISTS deleted_events ON events(session) WHERE body='{\"type\":\"deleted\"}';
            CREATE VIEW IF NOT EXISTS live_sessions AS SELECT * FROM sessions AS s WHERE NOT EXISTS
                (SELECT 1 FROM events WHERE session=s.id AND body='{\"type\":\"deleted\"}');
            CREATE UNIQUE INDEX IF NOT EXISTS prompts ON events(session,message)
                WHERE json_extract(body,'$.type')='user';",
        )?;
        // Concurrent first opens must agree on which legacy columns still need migration.
        let migration = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !migration.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('events') WHERE name='at')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            migration.execute_batch("ALTER TABLE events ADD COLUMN at INTEGER NOT NULL DEFAULT 0")?;
        }
        if !migration.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('events') WHERE name='image_receipt')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            migration.execute_batch("ALTER TABLE events ADD COLUMN image_receipt TEXT")?;
        }
        migration.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS image_receipts ON events(session,image_receipt) WHERE image_receipt IS NOT NULL")?;
        worktrees::upgrade(&migration)?;
        ownership::upgrade_spawns(&migration)?;
        migration.execute_batch("CREATE INDEX IF NOT EXISTS sidebar_session_events ON events(session,seq,json_extract(body,'$.type'),message)
            WHERE json_extract(body,'$.type') IN ('created','titleChanged','archiveChanged','user','done','sessionStarted','error')")?;
        titles::initialize(&migration)?;
        migration.commit()?;
        Ok(Self(db))
    }

    pub fn enqueue(&self, client: &str, body: &str) -> Result<i64> {
        self.0.execute(
            "INSERT INTO calls(client,body) VALUES(?,?)",
            params![client, body],
        )?;
        Ok(self.0.last_insert_rowid())
    }

    /// MCP issues one command per client. Poll without opening a write transaction.
    pub fn command_reply(&self, id: i64) -> Result<Option<String>> {
        Ok(self.0.query_row("SELECT reply FROM calls WHERE id=?", [id], |r| r.get(0))?)
    }

    pub fn forget_command(&self, id: i64) -> Result<()> {
        self.0.execute("DELETE FROM calls WHERE id=?", [id])?;
        Ok(())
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

    /// Keep the persisted external-owner marker shared by stdio and desktop hosts.
    pub fn register_external(&self, id: &str, cwd: &str) -> Result<()> {
        ensure!(!id.is_empty(), "invalid external parent");
        let changed = self.0.execute(
            "INSERT INTO sessions(id,harness,cwd) SELECT ?1,'opencode-host',?2 WHERE NOT EXISTS (SELECT 1 FROM projected_sessions WHERE id=?1)
            ON CONFLICT(id) DO UPDATE SET cwd=excluded.cwd WHERE sessions.harness='opencode-host'",
            params![id, cwd],
        )?;
        ensure!(changed == 1, "session is owned by Rune");
        Ok(())
    }

    pub fn parent(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT parent FROM live_sessions WHERE id=?", [id], |r| {
                r.get(0)
            })?)
    }

    // Desktop OpenCode sessions also use opencode-host. Only stdio workspaces
    // use mcp_ followed by the SHA-256 digest of the launch directory.
    pub fn workspace_child(&self, session: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions child JOIN sessions host ON child.parent=host.id
             WHERE child.id=? AND host.harness='opencode-host' AND host.id GLOB 'mcp_*'
             AND length(host.id)=68 AND substr(host.id,5) NOT GLOB '*[^0-9a-f]*')",
            [session], |row| row.get(0),
        )?)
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

    /// Scan sidebar-relevant journal entries and return only the latest metadata per chat.
    pub fn sidebar_rows(&self, through: i64) -> Result<Vec<Value>> {
        let mut query = self.0.prepare(
            "WITH marks AS (
                SELECT seq, session, message, json_extract(body,'$.type') AS kind,
                    max(CASE WHEN json_extract(body,'$.type')='user' THEN seq END)
                        OVER (PARTITION BY session ORDER BY seq) AS prompt,
                    max(CASE WHEN json_extract(body,'$.type')='error' THEN seq END)
                        OVER (PARTITION BY session,message ORDER BY seq) AS error_seq
                FROM events WHERE seq<=?1
                    AND json_extract(body,'$.type') IN ('created','titleChanged','archiveChanged','user','done','sessionStarted','error','rewind')
             ), latest AS (
                SELECT max(m.seq) AS seq, m.kind, m.error_seq FROM marks m
                WHERE m.kind!='error' AND (m.kind!='done' OR m.message=(SELECT message FROM events WHERE seq=m.prompt))
                GROUP BY m.session,m.kind
             )
             SELECT e.session, CASE l.kind
                WHEN 'user' THEN json_object('type','sidebarBusy')
                WHEN 'done' THEN json_object('type','sidebarIdle','status',json_extract(e.body,'$.status'),
                    'failed',coalesce(json_type(e.body,'$.error')='text',0) OR coalesce(json_type(err.body,'$.message')='text',0))
                ELSE e.body END, CAST(e.at AS INTEGER)
             FROM latest l JOIN events e ON e.seq=l.seq LEFT JOIN events err ON err.seq=l.error_seq ORDER BY e.seq",
        )?;
        let rows = query.query_map([through], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
        })?;
        rows.map(|row| {
            let (session, body, at) = row?;
            Ok(json!({"session":session,"at":at,"event":serde_json::from_str::<Value>(&body)?}))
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

    /// Background children can outlive a turn but never their harness process.
    pub fn close_children(&self, session: Option<&str>) -> Result<()> {
        self.0.execute(
            "WITH journal AS (
                SELECT session, seq, json_extract(body,'$.type') AS event,
                       CASE json_extract(body,'$.call.kind')
                           WHEN 'unknown' THEN json_extract(body,'$.call.name')
                           WHEN 'mcp' THEN json_extract(body,'$.call.tool')
                           ELSE json_extract(body,'$.call.kind')
                       END AS tool
                FROM events WHERE ?1 IS NULL OR session=?1
             )
             INSERT INTO events(session,message,body)
             SELECT session,'',json_object('type','childrenClosed') FROM journal
             WHERE event IN ('subagent','childrenClosed','deleted')
                OR (event='toolCall' AND (tool IN ('subagent','Agent') OR tool GLOB 'Agent: *'))
             GROUP BY session HAVING MAX(CASE WHEN event IN ('subagent','toolCall') THEN seq END)
                 > COALESCE(MAX(CASE WHEN event IN ('childrenClosed','deleted') THEN seq END),0)",
            [session],
        )?;
        Ok(())
    }

    pub fn recover(&self) -> Result<()> {
        // Pending replies belong to tasks in the previous manager process. A
        // new manager holds the exclusive lock and can settle them exactly once.
        self.0.execute("UPDATE calls SET reply=json_object('id',json_extract(body,'$.id'),'error','Session manager restarted')
            WHERE json_extract(reply,'$.pending')=1", [])?;
        self.0.execute("DELETE FROM plan_reviews", [])?;
        self.0.execute("UPDATE events SET image_receipt=NULL WHERE image_receipt IS NOT NULL", [])?;
        self.0.execute("INSERT INTO events(session,message,body)
            SELECT session,message,'{\"type\":\"done\",\"status\":\"interrupted\",\"error\":\"Session manager restarted\"}'
            FROM events GROUP BY session,message
            HAVING max(CASE WHEN json_extract(body,'$.type') IN ('user','turnResumed') THEN seq END)
            > coalesce(max(CASE WHEN json_extract(body,'$.type')='done' THEN seq END),0)",[])?;
        self.close_children(None)
    }

    pub fn create(
        &mut self,
        id: &str,
        harness: &str,
        cwd: &Path,
        parent: Option<&str>,
        source_checkout: Option<&Path>,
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
        let prepared_source: Option<String> = self.0.query_row(
            "SELECT source FROM worktrees WHERE operation=? AND directory=?",
            params![format!("session/{id}"), cwd], |r| r.get(0),
        ).optional()?;
        let source_checkout = source_checkout.or_else(|| prepared_source.as_deref().map(Path::new));
        let tx = self.0.transaction()?;
        tx.execute(
            "INSERT INTO sessions(id,harness,cwd,parent) VALUES(?,?,?,?)",
            params![id, harness, cwd, parent],
        )?;
        tx.execute(
            "INSERT INTO events(session,message,body,at) VALUES(?,'',?,unixepoch('subsec')*1000)",
            params![
                id,
                json!({"type":"created","harness":harness,"cwd":cwd,"parent":parent,"sourceCheckout":source_checkout}).to_string()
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
                "title": titles::current(&self.0, r.get_ref(0)?.as_str()?)?.unwrap_or(r.get(1)?),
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
            tx.execute("DELETE FROM parked_queues WHERE session=?", [id])?;
            tx.execute("DELETE FROM queued_prompts WHERE session=?", [id])?;
            tx.execute("DELETE FROM plan_reviews WHERE session=?", [id])?;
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

    /// Consumes the one-time receipt on its originating user message, even if a later
    /// start or steer is already journaled. Historical journal bodies stay immutable.
    pub fn take_image_inputs(database: &Path, session: &str, token: &str) -> Result<Option<Vec<String>>> {
        let db = Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(Duration::from_secs(5))?;
        let paths: Option<String> = db.query_row(
            "UPDATE events SET image_receipt=NULL WHERE session=? AND image_receipt=?
             RETURNING json_extract(body,'$.imageInputs')",
            params![session, token], |row| row.get(0),
        ).optional()?;
        Ok(paths.map(|paths| serde_json::from_str(&paths)).transpose()?)
    }

    // The manager serializes commands. Read the newest matching lifecycle event
    // so another window cannot answer an already resolved or interrupted form.
    pub fn async_question(&self, session: &str, request: &str) -> Result<(String, Value)> {
        self.require_owned(session)?;
        let (message, body): (String, String) = self.0.query_row(
            "SELECT message,body FROM events WHERE session=?1 AND (
                (json_extract(body,'$.type') IN ('asyncQuestion','inputResolved')
                    AND json_extract(body,'$.request')=?2)
                OR (json_extract(body,'$.type')='done' AND json_extract(body,'$.status') IN ('interrupted','errored'))
             ) ORDER BY seq DESC LIMIT 1",
            params![session, request], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?.context("input request expired")?;
        let event: Value = serde_json::from_str(&body)?;
        ensure!(event["type"] == "asyncQuestion", "input request expired");
        Ok((message, event))
    }

    pub fn latest_options(&self, session: &str) -> Result<Value> {
        let options: String = self.0.query_row(
            "SELECT json_extract(body,'$.options') FROM events WHERE session=?1
             AND json_extract(body,'$.type')='user' ORDER BY seq DESC LIMIT 1",
            [session], |r| r.get(0))?;
        Ok(serde_json::from_str(&options)?)
    }

    /// Only the latest user turn may be continued through its plan decision.
    pub fn plan_options(&self, session: &str, proposal: &str) -> Result<Value> {
        let options: String = self.0.query_row(
            "SELECT json_extract(body,'$.options') FROM events WHERE session=?1
             AND message=?2 AND json_extract(body,'$.type')='user'
             AND seq=(SELECT max(seq) FROM events WHERE session=?1 AND json_extract(body,'$.type')='user')
             AND EXISTS (SELECT 1 FROM events WHERE session=?1 AND message=?2 AND json_extract(body,'$.type')='planProposed')",
            params![session, proposal], |r| r.get(0)).optional()?.context("this plan has been superseded")?;
        Ok(serde_json::from_str(&options)?)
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
        // Projection and rewind read before writing. Reserve the writer first so a
        // concurrent bridge reply cannot invalidate the WAL snapshot mid-append.
        let tx = self.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(boundary) = body["rewoundFrom"].as_str().filter(|_| body["type"] == "user") { rewind::commit(&tx, session, boundary)?; }
        // A stopped or interrupted turn cannot consume its outstanding MCP call.
        if body["type"] == "done" {
            tx.execute("UPDATE events SET image_receipt=NULL WHERE session=? AND message=? AND image_receipt IS NOT NULL", params![session, message])?;
            tx.execute("DELETE FROM plan_reviews WHERE session=? AND answer IS NULL", [session])?;
        }
        if let Some(native) = native {
            tx.execute(
                "UPDATE sessions SET native=? WHERE id=?",
                params![native, session],
            )?;
        }
        let mut payload;
        let body = if let Some(call) = body["parentToolUseId"].as_str().filter(|_| body["type"] == "subagent") {
            payload = body.clone();
            payload["projectedSession"] = ownership::projection_id(&tx, session, call)?.into();
            &payload
        } else { body };
        tx.execute(
            "INSERT INTO events(session,message,body,at,image_receipt) VALUES(?,?,?,unixepoch('subsec')*1000,?)",
            params![session, message, serde_json::to_string(body)?, body["imageToken"].as_str().filter(|_| body["type"] == "user")],
        )?;
        let seq = tx.last_insert_rowid();
        if body["type"] == "user" { titles::first_prompt(&tx, session, body)?; }
        tx.commit()?;
        Ok(seq)
    }
}
