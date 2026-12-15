//! Local harness MCP calls reach the desktop that owns the review through the shared journal.
use super::Store;
use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

impl Store {
    pub fn request_finding(&self, session: &str, args: &Value) -> Result<String> {
        let id = Uuid::new_v4().to_string();
        self.0.execute(
            "DELETE FROM review_findings WHERE expires < unixepoch()",
            [],
        )?;
        self.0.execute(
            "INSERT INTO review_findings(id,session,args,expires) VALUES(?,?,?,unixepoch()+60)",
            params![id, session, args.to_string()],
        )?;
        Ok(id)
    }
    pub fn pending_findings(&self) -> Result<Vec<Value>> {
        let mut stmt = self.0.prepare(
            "SELECT f.id,f.session,f.args,
                    (SELECT e.body FROM events e JOIN live_sessions s ON s.id=e.session
                     WHERE e.session=f.session AND s.harness!='opencode-host'
                       AND json_extract(e.body,'$.type')='created'
                     ORDER BY e.seq LIMIT 1)
             FROM review_findings f
             WHERE f.answer IS NULL AND f.expires >= unixepoch() ORDER BY f.rowid",
        )?;
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?
        .map(|row| {
            let (id, session, args, created) = row?;
            let origin = created.as_deref().map(serde_json::from_str::<Value>).transpose()?;
            Ok(json!({"id":id,"session":session,"origin":origin,"args":serde_json::from_str::<Value>(&args)?}))
        })
        .collect()
    }
    pub fn answer_finding(&self, id: &str, answer: &Value) -> Result<()> {
        self.0.execute(
            "UPDATE review_findings SET answer=? WHERE id=? AND answer IS NULL",
            params![answer.to_string(), id],
        )?;
        Ok(())
    }
    pub fn finding_answer(&self, id: &str) -> Result<Option<Value>> {
        let answer: Option<String> = self
            .0
            .query_row("SELECT answer FROM review_findings WHERE id=?", [id], |r| {
                r.get(0)
            })
            .optional()?
            .context("review tool request expired")?;
        answer.map(|s| Ok(serde_json::from_str(&s)?)).transpose()
    }
    pub fn forget_finding(&self, id: &str) -> Result<()> {
        self.0
            .execute("DELETE FROM review_findings WHERE id=?", [id])?;
        Ok(())
    }
}
