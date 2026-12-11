//! packages/app/src/session/fork.ts keeps the history strictly above the chosen prompt.
use super::Store;
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};

impl Store {
    pub fn fork(
        &mut self,
        source: &str,
        destination: &str,
        before: Option<&str>,
        title: &str,
    ) -> Result<Value> {
        let staged = self.boundary(source)?;
        let before = before.or(staged.as_deref());
        let tx = self.0.transaction()?;
        let created: String = tx.query_row(
            "SELECT body FROM events JOIN live_sessions ON session=id WHERE session=? AND parent IS NULL
             AND harness!='opencode-host' AND json_extract(body,'$.type')='created' LIMIT 1",
            [source], |r| r.get(0),
        )?;
        let mut info: Value = serde_json::from_str(&created)?;
        let end: Option<i64> = before.map(|id| tx.query_row(
            "SELECT seq FROM events WHERE session=? AND message=? AND json_extract(body,'$.type')='user'",
            params![source,id], |r| r.get(0),
        )).transpose()?;
        tx.execute(
            "INSERT INTO sessions(id,harness,cwd) SELECT ?,harness,cwd FROM sessions WHERE id=?",
            params![destination, source],
        )?;
        info["forked"] = json!(true);
        tx.execute(
            "INSERT INTO events(session,message,body) VALUES(?,'',?)",
            params![destination, info.to_string()],
        )?;
        // Never replay source runtime handles, approval requests, or child ownership.
        tx.execute("INSERT INTO events(session,message,body,at)
            SELECT ?1,?1 || '_' || message,json_remove(body,'$.projectedSession'),at FROM events WHERE session=?2 AND (?3 IS NULL OR seq<?3)
            AND json_extract(body,'$.type') IN ('user','textDelta','reasoningDelta','toolCall','toolResult','done','error')
            ORDER BY seq", params![destination,source,end])?;
        tx.execute(
            "INSERT INTO events(session,message,body) VALUES(?,'',?)",
            params![
                destination,
                json!({"type":"titleChanged","source":"fork","title":title}).to_string()
            ],
        )?;
        tx.commit()?;
        info["session"] = json!(destination);
        info["title"] = json!(title);
        Ok(info)
    }

    /// The new native thread has no resume token. Seed its first turn from the fork's journal.
    pub fn fork_prompt(&self, session: &str, boundary: Option<&str>, prompt: String) -> Result<String> {
        let forked: bool = self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE session=? AND (json_extract(body,'$.forked')=1 OR json_extract(body,'$.committed') IS NOT NULL))",
            [session], |r| r.get(0),
        )?;
        if !forked && boundary.is_none() {
            return Ok(prompt);
        }
        let mut query = self.0.prepare("SELECT json_extract(body,'$.type'),coalesce(json_extract(body,'$.text'),body)
            FROM events WHERE session=?1 AND (?2 IS NULL OR seq<(SELECT seq FROM events WHERE session=?1 AND message=?2 AND json_extract(body,'$.type')='user')) AND json_extract(body,'$.type') IN ('user','textDelta','toolCall','toolResult') ORDER BY seq")?;
        let mut history = String::new();
        let mut assistant = false;
        for row in query.query_map(params![session,boundary], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (kind, text) = row?;
            if kind == "user" {
                history.push_str("\nUser: ");
            } else if kind == "toolCall" || kind == "toolResult" {
                history.push_str("\nTool event: ");
            } else if !assistant {
                history.push_str("\nAssistant: ");
            }
            assistant = kind == "textDelta";
            history.push_str(&text);
        }
        if history.is_empty() {
            return Ok(prompt);
        }
        Ok(format!(
            "Previous conversation:{history}\n\nCurrent user message:\n{prompt}"
        ))
    }
}
