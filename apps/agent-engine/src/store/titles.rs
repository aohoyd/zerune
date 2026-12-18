//! The latest title event is both the durable title and its notification to connected windows.
use super::{Connection, OptionalExtension, Result, Store, Value, json};
use anyhow::ensure;
use rusqlite::{Transaction, params};

pub(super) fn initialize(tx: &Transaction<'_>) -> Result<()> {
    let installed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='session_title_events')", [], |r| r.get(0),
    )?;
    if installed { return Ok(()); }
    tx.execute_batch("CREATE INDEX session_title_events ON events(session,seq) WHERE json_extract(body,'$.type')='titleChanged'")?;
    // Existing chats showed the first prompt as their title. Materialize that same title
    // once so replay and cold lookups see it even before any more turns are submitted.
    let mut query = tx.prepare(
        "SELECT id, (SELECT body FROM events WHERE session=s.id AND json_extract(body,'$.type')='user' ORDER BY seq LIMIT 1)
         FROM live_sessions s WHERE harness!='opencode-host'",
    )?;
    let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?;
    for row in rows {
        let (id, body) = row?;
        if let Some(body) = body {
            first_prompt(tx, &id, &serde_json::from_str(&body)?)?;
        }
    }
    Ok(())
}

pub(super) fn current(db: &Connection, session: &str) -> rusqlite::Result<Option<String>> {
    db.query_row(
        "SELECT json_extract(body,'$.title') FROM events WHERE session=? AND json_extract(body,'$.type')='titleChanged' ORDER BY seq DESC LIMIT 1",
        [session], |r| r.get(0),
    ).optional()
}

pub(super) fn first_prompt(tx: &Transaction<'_>, session: &str, body: &Value) -> Result<()> {
    if current(tx, session)?.is_some() { return Ok(()); }
    let text = body["text"].as_str().unwrap_or_default();
    let line = text.lines().find(|line| !line.is_empty() && !line.starts_with("[Message from Rune chat")).unwrap_or(text);
    let fallback = (!line.trim().is_empty()).then_some(line)
        .or_else(|| body["metadata"]["comments"][0]["comment"].as_str())
        .or_else(|| body["metadata"]["comments"][0]["text"].as_str())
        .or_else(|| body["metadata"]["attachments"][0]["name"].as_str());
    if let Some(title) = fallback {
        write(tx, session, &title.chars().take(72).collect::<String>(), "prompt")?;
    }
    Ok(())
}

fn write(tx: &Transaction<'_>, session: &str, title: &str, source: &str) -> Result<()> {
    let event = json!({"type":"titleChanged","title":title,"source":source});
    tx.execute("INSERT INTO events(session,message,body) VALUES(?,'',?)", params![session, event.to_string()])?;
    Ok(())
}

impl Store {
    pub fn rename(&mut self, session: &str, title: &str) -> Result<Value> {
        let title = title.trim();
        ensure!(!title.is_empty(), "session title is empty");
        let tx = self.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let owned: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM live_sessions WHERE id=? AND harness!='opencode-host')", [session], |r| r.get(0))?;
        ensure!(owned, "expected a Rune-owned session");
        write(&tx, session, title, "manual")?;
        tx.commit()?;
        Ok(Value::Null)
    }
}

impl Store {
    /// Capture the title revision with the first user request. A live automatic request must
    /// identify that exact turn and still have its prompt-derived fallback.
    pub fn title_request(&self, session: &str, first_message: Option<&str>) -> Result<Option<crate::titles::Request>> {
        use crate::titles::{Prompt, Request};
        let row = self.0.query_row(
            "SELECT s.harness,t.seq,substr(COALESCE(NULLIF(trim(json_extract(u.body,'$.text')),''),json_extract(t.body,'$.title')),1,4096),
                    u.seq,substr(json_extract(t.body,'$.title'),1,100)
             FROM live_sessions s
             JOIN events u ON u.seq=(SELECT seq FROM events WHERE session=s.id AND json_extract(body,'$.type')='user' ORDER BY seq LIMIT 1)
             JOIN events t ON t.seq=(SELECT seq FROM events WHERE session=s.id AND json_extract(body,'$.type')='titleChanged' ORDER BY seq DESC LIMIT 1)
             WHERE s.id=?1 AND s.harness IN ('claude-code','codex')
             AND (?2 IS NULL OR (u.message=?2 AND json_extract(t.body,'$.source')='prompt'))",
            params![session,first_message], |r| Ok((
                r.get(0)?, r.get(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get(4)?,
            )),
        ).optional()?;
        let Some((harness, revision, original, first, current)) = row else { return Ok(None) };
        let prompt = if first_message.is_some() {
            Prompt::Initial(original)
        } else {
            // packages/core/src/session/title.ts preserves the first request and the tail
            // of the conversation. Exclude tools, reasoning and any staged rewind.
            let boundary = self.boundary(session)?;
            let mut query = self.0.prepare(
                "SELECT json_extract(body,'$.type'), substr(json_extract(body,'$.text'), -?4)
                 FROM events WHERE session=?1 AND seq>?2 AND (?3 IS NULL OR seq<(
                     SELECT seq FROM events WHERE session=?1 AND message=?3 AND json_extract(body,'$.type')='user'
                 )) AND json_extract(body,'$.type') IN ('user','userMessage','textDelta')
                 AND json_type(body,'$.text')='text' ORDER BY seq DESC LIMIT 2048",
            )?;
            let original: String = original.chars().take(2000).collect();
            let budget = 7600 - original.chars().count();
            let rows = query.query(params![session, first, boundary, budget])?;
            let recent = super::excerpt::messages(rows, budget)?;
            Prompt::Regenerate { original, recent, current }
        };
        Ok(Some(Request { session: session.to_owned(), harness, revision, prompt }))
    }

    pub fn finish_title(&mut self, request: &crate::titles::Request, title: &str) -> Result<()> {
        let tx = self.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Compare event IDs even if a manual rename chose exactly the previous title.
        let eligible: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM live_sessions s WHERE s.id=?1 AND ?2=(
              SELECT seq FROM events WHERE session=s.id AND json_extract(body,'$.type')='titleChanged' ORDER BY seq DESC LIMIT 1))",
            params![request.session,request.revision], |r| r.get(0),
        )?;
        if eligible && current(&tx, &request.session)?.as_deref() != Some(title) {
            write(&tx, &request.session, title, "generated")?;
        }
        tx.commit()?;
        Ok(())
    }
}
