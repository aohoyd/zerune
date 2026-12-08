//! Durable identities for the sidecar's journals and read-only views of native subagents.
use super::{Connection, OptionalExtension, Path, Result, Store, Value, json};
use rusqlite::{OpenFlags, Transaction, params};

impl Store {
    pub fn ownership(&self) -> Result<Value> {
        Self::ownership_in(&self.0)
    }

    pub fn cold_ownership(path: &Path) -> Result<Value> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Self::ownership_in(&db)
    }

    fn ownership_in(db: &Connection) -> Result<Value> {
        let mut query = db.prepare("SELECT id FROM sessions WHERE harness!='opencode-host'")?;
        let ids = query.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut query = db.prepare("SELECT id,journal FROM projected_sessions")?;
        let children = query.query_map([], |row| Ok((row.get::<_,String>(0)?, row.get::<_,String>(1)?)))?
            .collect::<rusqlite::Result<std::collections::BTreeMap<_,_>>>()?;
        Ok(json!({"journals":ids,"children":children}))
    }

    pub fn require_owned(&self, id: &str) -> Result<()> {
        let (harness, _, _) = self.session(id)?;
        anyhow::ensure!(harness != "opencode-host", "expected a Rune-owned session");
        Ok(())
    }
}

/// Upgrade old spawn records, reusing any identity already allocated on first output.
/// The insert trigger covers managers that keep running across a desktop upgrade.
pub(super) fn upgrade_spawns(tx: &Transaction<'_>) -> Result<()> {
    const MISSING: &str = "json_extract(body,'$.type')='toolCall' AND json_type(body,'$.projectedSession') IS NULL
        AND ((json_extract(body,'$.call.kind')='unknown' AND (json_extract(body,'$.call.name')='Agent' OR json_extract(body,'$.call.name') GLOB 'Agent: *'))
          OR (json_extract(body,'$.call.kind')='mcp' AND (json_extract(body,'$.call.tool')='Agent' OR json_extract(body,'$.call.tool') GLOB 'Agent: *'))) AND json_type(body,'$.id')='text'";
    install_projection(tx, "unprojected_spawns", "project_agent_spawn", MISSING, "$.id")?;
    install_projection(tx, "unprojected_child_events", "project_agent_event",
        "json_extract(body,'$.type')='subagent' AND json_type(body,'$.projectedSession') IS NULL
         AND json_type(body,'$.parentToolUseId')='text'", "$.parentToolUseId")
}

fn install_projection(tx: &Transaction<'_>, index: &str, trigger: &str, missing: &str, call_path: &str) -> Result<()> {
    tx.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS {index} ON events(seq) WHERE {missing};
         CREATE TRIGGER IF NOT EXISTS {trigger} AFTER INSERT ON events
         WHEN EXISTS (SELECT 1 FROM events WHERE seq=NEW.seq AND {missing})
         BEGIN
            INSERT INTO projected_sessions(id,journal,call)
                VALUES ('ses_' || lower(hex(randomblob(16))), NEW.session, json_extract(NEW.body,'{call_path}'))
                ON CONFLICT(journal,call) DO NOTHING;
            UPDATE events SET body=json_set(NEW.body,'$.projectedSession',
                (SELECT id FROM projected_sessions WHERE journal=NEW.session AND call=json_extract(NEW.body,'{call_path}')))
                WHERE seq=NEW.seq;
         END;"
    ))?;
    let rows = tx.prepare(&format!("SELECT seq,session,json_extract(body,'{call_path}') FROM events WHERE {missing}"))?
        .query_map([], |r| Ok((r.get::<_,i64>(0)?, r.get::<_,String>(1)?, r.get::<_,String>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (seq, journal, call) in rows {
        let id = projection_id(tx, &journal, &call)?;
        tx.execute("UPDATE events SET body=json_set(body,'$.projectedSession',?2) WHERE seq=?1", params![seq,id])?;
    }
    Ok(())
}

pub(super) fn projection_id(tx: &Transaction<'_>, journal: &str, call: &str) -> Result<String> {
    let id: Option<String> = tx.query_row("SELECT id FROM projected_sessions WHERE journal=? AND call=?",
        params![journal, call], |row| row.get(0)).optional()?;
    let id = match id {
        Some(id) => id,
        None => {
            let id = format!("ses_{}", uuid::Uuid::new_v4().simple());
            tx.execute("INSERT INTO projected_sessions(id,journal,call) VALUES(?,?,?)", params![id,journal,call])?;
            id
        }
    };
    Ok(id)
}
