//! Read a cold deep link without starting a harness or opening the journal for writing.
use super::{Connection, OptionalExtension, Path, Result, Store, Value, json};
use rusqlite::OpenFlags;

impl Store {
    pub fn lookup(path: &Path, id: &str) -> Result<Vec<Value>> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let projection = db.query_row("SELECT journal,call FROM projected_sessions WHERE id=?", [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).optional()?;
        let journal = projection.as_ref().map_or(id, |p| p.0.as_str());
        let mut query = db.prepare(
            "WITH RECURSIVE ancestors(id) AS (
                SELECT id FROM live_sessions WHERE id=?1 AND harness!='opencode-host'
                UNION SELECT s.parent FROM live_sessions s JOIN ancestors a ON a.id=s.id WHERE s.parent IS NOT NULL
             ) SELECT s.id,s.harness,s.cwd,s.parent,
                    (SELECT CAST(at AS INTEGER) FROM events WHERE session=s.id ORDER BY seq LIMIT 1)
               FROM ancestors a JOIN live_sessions s ON s.id=a.id WHERE s.harness!='opencode-host'",
        )?;
        let mut rows = query.query_map([journal], |row| {
            let harness = row.get::<_, String>(1)?;
            let created = row.get::<_, Option<i64>>(4)?.unwrap_or_default();
            let title = super::titles::current(&db, &row.get::<_, String>(0)?)?.unwrap_or_else(|| harness.clone());
            Ok(json!({"time":{"created":created,"updated":created},"id":row.get::<_,String>(0)?, "agent":harness, "title":title,
                "location":{"directory":row.get::<_,String>(2)?}, "parentID":row.get::<_,Option<String>>(3)?}))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        let Some((_, call)) = &projection else { return Ok(rows) };
        let Some(parent) = rows.iter().find(|row| row["id"] == journal) else { return Ok(Vec::new()) };
        let spawn: Option<(String, i64)> = db.query_row(
            "SELECT spawn.body, CAST(child.at AS INTEGER) FROM events child JOIN events spawn
               ON spawn.session=child.session AND spawn.seq<child.seq
             WHERE child.session=?1 AND json_extract(child.body,'$.type')='subagent'
               AND json_extract(child.body,'$.parentToolUseId')=?2
               AND json_extract(spawn.body,'$.type')='toolCall' AND json_extract(spawn.body,'$.id')=?2
             ORDER BY child.seq, spawn.seq DESC LIMIT 1", [journal, call.as_str()], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        let Some((spawn, created)) = spawn else { return Ok(Vec::new()) };
        let spawn: Value = serde_json::from_str(&spawn)?;
        let tool = &spawn["call"];
        let input = &tool["input"];
        let name = tool["name"].as_str().or_else(|| tool["tool"].as_str()).unwrap_or_default();
        let title = input["description"].as_str()
            .or_else(|| name.strip_prefix("Agent: "))
            .or_else(|| input["prompt"].as_str()).unwrap_or_default();
        rows.push(json!({"time":{"created":created,"updated":created},"id":id, "parentID":journal, "projectionJournal":journal,
            "location":parent["location"], "title":title,"agent":input["subagent_type"].as_str().unwrap_or_default()}));
        Ok(rows)
    }
}
