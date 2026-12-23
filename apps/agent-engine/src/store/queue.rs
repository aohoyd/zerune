//! Durable queue for external harnesses. Stop parks a session through the end of its
//! turn, including follow-ups accepted while the harness is still stopping.
use super::Store;

#[derive(Clone, Copy, PartialEq)]
enum QueueState {
    Ready,
    Parked,
}

pub(crate) enum Event<'a> {
    Stop,
    Resume(&'a str),
    Begin,
}

enum Effect {
    None,
    Park,
    Release,
}

impl QueueState {
    fn step(&mut self, event: Event<'_>, head: Option<&str>) -> Effect {
        match (*self, event) {
            (Self::Ready, Event::Stop) => {
                *self = Self::Parked;
                Effect::Park
            }
            (Self::Parked, Event::Resume(message)) if head == Some(message) => {
                *self = Self::Ready;
                Effect::Release
            }
            (Self::Parked, Event::Begin) if head.is_none() => {
                *self = Self::Ready;
                Effect::Release
            }
            _ => Effect::None,
        }
    }
}
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};

impl Store {
    pub fn queue_prompt(&self, session: &str, message: &str, body: &str) -> Result<()> {
        self.0.execute("INSERT INTO queued_prompts(session,message,body) VALUES(?,?,?) ON CONFLICT(session,message) DO NOTHING", params![session,message,body])?;
        Ok(())
    }

    pub fn has_queued_prompt(&self, session: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM queued_prompts WHERE session=?)",
            [session],
            |row| row.get(0),
        )?)
    }

    pub fn queue_event(&self, session: &str, event: Event<'_>) -> Result<()> {
        // Only the manager changes queues. A resume click names the displayed head so
        // a stale action from another window cannot release its replacement.
        let (parked, head): (bool, Option<String>) = self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM parked_queues WHERE session=?1),
                (SELECT message FROM queued_prompts WHERE session=?1 ORDER BY rowid LIMIT 1)",
            [session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut state = if parked {
            QueueState::Parked
        } else {
            QueueState::Ready
        };
        match state.step(event, head.as_deref()) {
            Effect::None => {}
            Effect::Park => {
                self.0.execute(
                    "INSERT INTO parked_queues SELECT id FROM live_sessions WHERE id=?",
                    [session],
                )?;
            }
            Effect::Release => {
                self.0
                    .execute("DELETE FROM parked_queues WHERE session=?", [session])?;
            }
        }
        Ok(())
    }

    pub fn queued_heads(&self) -> Result<Vec<(String, String)>> {
        let mut query = self.0.prepare("SELECT session,message FROM queued_prompts WHERE rowid IN
            (SELECT MIN(rowid) FROM queued_prompts WHERE session NOT IN (SELECT session FROM parked_queues)
            AND (SELECT json_extract(body,'$.boundary') FROM events WHERE session=queued_prompts.session
                 AND json_extract(body,'$.type')='rewind' ORDER BY seq DESC LIMIT 1) IS NULL GROUP BY session) ORDER BY rowid")?;
        Ok(query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn queued_body(&self, session: &str, message: &str) -> Result<String> {
        Ok(self.0.query_row(
            "SELECT body FROM queued_prompts WHERE session=? AND message=?",
            params![session, message],
            |row| row.get(0),
        )?)
    }

    pub fn dequeue_prompt(&self, session: &str, message: &str) -> Result<()> {
        self.0.execute(
            "DELETE FROM queued_prompts WHERE session=? AND message=?",
            params![session, message],
        )?;
        Ok(())
    }

    pub fn changed_queue(
        &self,
        previous: &mut Option<Vec<(String, String, bool)>>,
    ) -> Result<Option<Vec<Value>>> {
        // Both reads use the same WAL snapshot. A concurrent Stop or Send cannot
        // pair a new display with an old key and leave a window showing stale rows.
        let tx = self.0.unchecked_transaction()?;
        let mut stmt = tx.prepare("SELECT q.session,q.message,p.session IS NOT NULL FROM queued_prompts q LEFT JOIN parked_queues p USING(session) ORDER BY q.rowid")?;
        let keys = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if previous.as_ref() == Some(&keys) {
            return Ok(None);
        }
        let mut stmt = tx.prepare("SELECT q.session,q.message,p.session IS NOT NULL,
            substr(trim(json_extract(q.body,'$.text'),char(9,10,11,12,13,32)),1,160),
            json_extract(q.body,'$.extras.metadata.comments'),
            coalesce(json_array_length(q.body,'$.extras.metadata.attachments'),0),
            substr(coalesce(json_extract(q.body,'$.extras.metadata.attachments[0].name'),
                nullif(trim(json_extract(q.body,'$.extras.context')),''), 'Attachment'),1,160)
            FROM queued_prompts q LEFT JOIN parked_queues p USING(session) ORDER BY q.rowid")?;
        let rows = stmt
            .query_map([], display_row)?
            .collect::<rusqlite::Result<_>>()?;
        *previous = Some(keys);
        Ok(Some(rows))
    }
}

fn display_field(key: &str, value: &str, limit: usize) -> String {
    // packages/desktop/features/inbox/src/queue/view/label.rs uses the basename.
    if key == "path" {
        if let Some((start, ch)) = value.char_indices().nth_back(limit - 1)
            && start > 0
        {
            return format!("…{}", &value[start + ch.len_utf8()..]);
        }
        return value.to_owned();
    }
    value.chars().take(limit).collect()
}

// Keep the stored command intact. Project only the display fields onto the bridge.
fn display_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let text = row.get_ref(3)?.as_str().unwrap_or_default().trim();
    let comments = row.get_ref(4)?.as_bytes().ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(bytes).ok())
        .unwrap_or_default();
    let files: usize = row.get(5)?;
    let mut quotes = 0usize;
    let mut file_comments = 0usize;
    let mut first_quote = None;
    let mut first_note = None;
    let mut first_file = None;
    // Same priority as packages/desktop/features/inbox/src/queue/view/label.rs.
    for c in &comments {
        match c["type"].as_str() {
            Some("quote") => {
                quotes += 1;
                if c["text"].as_str().is_some_and(|s| !s.trim().is_empty()) {
                    first_quote.get_or_insert(c);
                }
            }
            Some("note") => {
                quotes += 1;
                first_note.get_or_insert(c);
            }
            _ if c["path"].is_string() => {
                file_comments += 1;
                first_file.get_or_insert(c);
            }
            _ => {}
        }
    }
    let primary = first_quote.or(first_note).or(first_file).filter(|_| text.is_empty());
    // Older desktops only read text. Prefer a comment label or attachment name
    // before falling back to the model context in the SQL projection.
    let fallback = if !text.is_empty() {
        text.to_owned()
    } else if let Some(c) = primary {
        ["text", "title", "label", "path", "comment"].iter()
            .find_map(|&k| c[k].as_str().map(str::trim).filter(|s| !s.is_empty())
                .map(|s| display_field(k, s, 160)))
            .unwrap_or_else(|| "Attachment".into())
    } else {
        row.get_ref(6)?.as_str().unwrap_or_default().to_owned()
    };
    let mut out = json!({
        "session": row.get::<_, String>(0)?, "message": row.get::<_, String>(1)?,
        "parked": row.get::<_, bool>(2)?, "text": fallback,
        "attachmentsOnly": text.is_empty() && primary.is_none() && files > 0,
        "quotes": quotes, "fileComments": file_comments, "files": files,
    });
    if let Some(c) = primary {
        let field = |key: &str| c[key].as_str().map(|s| display_field(key, s.trim(), 600));
        let mut preview = match c["type"].as_str() {
            Some("quote") => json!({"type":"quote", "text":field("text")}),
            // PromptComment::parse requires a subject. The display copy needs no model context.
            Some("note") => json!({"type":"note", "origin":field("origin"), "subject":"",
                "title":field("title"), "label":field("label"), "icon":field("icon")}),
            _ => json!({"type":"file", "path":field("path"), "selection":{
                "startLine":c["selection"]["startLine"].as_u64(), "endLine":c["selection"]["endLine"].as_u64()}}),
        };
        preview["comment"] = json!(field("comment"));
        out["preview"] = preview;
    }
    Ok(out)
}
