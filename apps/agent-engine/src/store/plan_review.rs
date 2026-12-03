//! Saved-file reviews wait outside the agent turn loop, so the desktop remains
//! free to receive a decision while the originating MCP call is suspended.
use super::Store;
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::io::Read;
use std::path::Path;
use uuid::Uuid;

fn snapshot(directory: &str, requested: &str) -> Result<String> {
    let root = Path::new(directory).canonicalize()?;
    let workspace = cap_std::fs::Dir::open_ambient_dir(&root, cap_std::ambient_authority())?;
    // Resolve existing workspace-local symlinks, including absolute ones, then open
    // beneath the pinned root so concurrent renames cannot change the boundary.
    let path = root.join(requested).canonicalize()?;
    let relative = path.strip_prefix(&root).context("plan must be inside the session workspace")?;
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
    }
    let file = workspace.open_with(relative, &options)?;
    ensure!(file.metadata()?.is_file(), "plan must be a regular file");
    let mut text = String::new();
    const MAX_PLAN_BYTES: usize = 4 * 1024 * 1024;
    file
        .take((MAX_PLAN_BYTES + 1) as u64)
        .read_to_string(&mut text)?;
    ensure!(
        text.len() <= MAX_PLAN_BYTES,
        "plan exceeds the 4 MiB review limit"
    );
    ensure!(!text.trim().is_empty(), "plan file is empty");
    Ok(text)
}

impl Store {
    pub fn request_review(&self, session: &str, path: &str) -> Result<String> {
        let (_, directory, _) = self.session(session)?;
        let text = snapshot(&directory, path)?;
        let call = Uuid::new_v4().to_string();
        // A cancelled tool process can leave its row behind. A later request
        // replaces that stale revision; its old decision cannot target the new file.
        self.0.execute(
            "INSERT INTO plan_reviews(call,session,path,revision,markdown) VALUES(?1,?2,?3,?1,?4)
             ON CONFLICT(session) WHERE answer IS NULL DO UPDATE SET call=excluded.call,path=excluded.path,
             revision=excluded.revision,markdown=excluded.markdown",
            params![call, session, path, text],
        )?;
        Ok(call)
    }

    pub fn review_revisions(&self) -> Result<Vec<String>> {
        let mut query = self
            .0
            .prepare("SELECT revision FROM plan_reviews WHERE answer IS NULL ORDER BY session")?;
        Ok(query
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn waiting_on_saved_plan(&self, session: &str, message: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM plan_reviews WHERE session=?1 AND answer IS NULL AND
                ?2=(SELECT message FROM events WHERE session=?1 AND json_extract(body,'$.type')='user' ORDER BY seq DESC LIMIT 1))",
            params![session, message], |row| row.get(0),
        )?)
    }

    pub fn pending_reviews(&self) -> Result<Vec<Value>> {
        let mut query = self.0.prepare("SELECT session,revision,markdown FROM plan_reviews WHERE answer IS NULL ORDER BY session")?;
        Ok(query
            .query_map([], |r| {
                Ok(json!({
                    "session": r.get::<_, String>(0)?, "revision": r.get::<_, String>(1)?,
                    "markdown": r.get::<_, String>(2)?
                }))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn review_answer(&self, call: &str) -> Result<Option<String>> {
        self.0
            .query_row(
                "SELECT answer FROM plan_reviews WHERE call=?",
                [call],
                |r| r.get(0),
            )
            .optional()?
            .context("plan review was closed or replaced")
    }

    pub fn forget_review(&self, call: &str) -> Result<()> {
        self.0
            .execute("DELETE FROM plan_reviews WHERE call=?", [call])?;
        Ok(())
    }

    pub fn cancel_review(&self, session: &str, revision: &str) -> Result<Value> {
        self.0.execute(
            "DELETE FROM plan_reviews WHERE session=? AND revision=? AND answer IS NULL",
            params![session, revision],
        )?;
        Ok(Value::Null)
    }

    pub fn decide_review(
        &mut self,
        session: &str,
        revision: &str,
        feedback: Option<String>,
    ) -> Result<Value> {
        let (_, directory, _) = self.session(session)?;
        let tx = self
            .0
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (path, old): (String, String) = tx.query_row("SELECT path,markdown FROM plan_reviews WHERE session=? AND revision=? AND answer IS NULL",
            params![session, revision], |r| Ok((r.get(0)?, r.get(1)?))).optional()?.context("this plan review has expired")?;
        let current = snapshot(&directory, &path)?;
        let changed = current != old;
        if !changed {
            let answer = match feedback {
                Some(comments) => json!({"decision":"reject","comments":comments}),
                None => json!({"decision":"approve"}),
            };
            tx.execute(
                "UPDATE plan_reviews SET answer=? WHERE revision=?",
                params![answer.to_string(), revision],
            )?;
        } else {
            tx.execute(
                "UPDATE plan_reviews SET revision=?, markdown=? WHERE revision=?",
                params![Uuid::new_v4().to_string(), current, revision],
            )?;
        }
        tx.commit()?;
        Ok(json!({"changed":changed}))
    }
}
