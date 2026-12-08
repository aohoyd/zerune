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
