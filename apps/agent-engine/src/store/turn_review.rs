//! Review ownership follows journal events, including committed rewinds and chat deletion.
//! One engine database owns the namespace. Project keys are canonical Git common directories.
pub(crate) mod payload;
mod summaries;

use super::Store;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const MAX_TURNS: i64 = 20;

pub(crate) fn project_id(project: &str) -> String {
    format!("{:x}", Sha256::digest(project.as_bytes()))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Key {
    pub session: String,
    pub seq: i64,
}

#[derive(Clone, Debug)]
pub(crate) struct Capture {
    pub key: Key,
    pub project: String,
    pub generation: i64,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Totals {
    pub files: u32,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum Outcome {
    Empty,
    Changed(Totals),
    Unavailable,
    Expired,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Omission {
    Binary,
    Oversized,
    Unsupported,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum State {
    Enabled,
    Disabled,
}

pub(crate) struct Preference {
    pub state: State,
    pub generation: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Event {
    Enable,
    Disable,
    Clear,
}

enum Effect {
    None,
    Save,
    Cancel,
    Clear,
}

fn step(state: &mut State, event: Event) -> Effect {
    match (*state, event) {
        (State::Disabled, Event::Enable) => {
            *state = State::Enabled;
            Effect::Save
        }
        (State::Enabled, Event::Disable) => {
            *state = State::Disabled;
            Effect::Cancel
        }
        (_, Event::Clear) => Effect::Clear,
        _ => Effect::None,
    }
}

pub(super) fn initialize(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS turn_review_projects (
            project TEXT PRIMARY KEY, generation INTEGER NOT NULL, enabled INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS turn_review_settings (
            id INTEGER PRIMARY KEY CHECK(id=1), enabled INTEGER NOT NULL);
         INSERT OR IGNORE INTO turn_review_settings VALUES(1,1);
         CREATE TABLE IF NOT EXISTS turn_reviews (
            seq INTEGER PRIMARY KEY REFERENCES events(seq) ON DELETE CASCADE,
            session TEXT NOT NULL, project TEXT NOT NULL, completed INTEGER, outcome TEXT,
            overlap INTEGER NOT NULL DEFAULT 0, bytes INTEGER NOT NULL DEFAULT 0,
            CHECK ((completed IS NULL) = (outcome IS NULL)));
         CREATE INDEX IF NOT EXISTS turn_reviews_by_session ON turn_reviews(session,completed,seq);
         CREATE INDEX IF NOT EXISTS turn_reviews_by_project ON turn_reviews(project);
         CREATE INDEX IF NOT EXISTS turn_reviews_oldest ON turn_reviews(completed,seq) WHERE completed IS NOT NULL;
         CREATE TABLE IF NOT EXISTS turn_review_expired (
            seq INTEGER PRIMARY KEY REFERENCES events(seq) ON DELETE CASCADE,
            session TEXT NOT NULL, project TEXT NOT NULL, completed INTEGER NOT NULL);
         CREATE INDEX IF NOT EXISTS turn_expired_by_session ON turn_review_expired(session,completed,seq);
         CREATE INDEX IF NOT EXISTS turn_expired_by_project ON turn_review_expired(project);
         CREATE TABLE IF NOT EXISTS turn_review_files (
            seq INTEGER NOT NULL REFERENCES turn_reviews(seq) ON DELETE CASCADE,
            ordinal INTEGER NOT NULL, meta TEXT NOT NULL, codec INTEGER NOT NULL,
            decoded INTEGER NOT NULL, patch BLOB NOT NULL,
            PRIMARY KEY(seq,ordinal)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS turn_review_revision (
            id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
         INSERT OR IGNORE INTO turn_review_revision VALUES(1,0);
         CREATE TRIGGER IF NOT EXISTS turn_review_published AFTER UPDATE OF completed ON turn_reviews
            BEGIN UPDATE turn_review_revision SET revision=revision+1; END;
         CREATE TRIGGER IF NOT EXISTS turn_review_removed AFTER DELETE ON turn_reviews
            WHEN OLD.completed IS NOT NULL
            BEGIN UPDATE turn_review_revision SET revision=revision+1; END;
         CREATE TRIGGER IF NOT EXISTS turn_review_rewound AFTER INSERT ON events
            WHEN NEW.message='' AND json_extract(NEW.body,'$.type') IN ('rewind','deleted')
            BEGIN UPDATE turn_review_revision SET revision=revision+1; END;",
    )?;
    Ok(())
}

// A steer can be cut while the initiating prompt survives. A pending
// compression job belongs to the kept prefix only if its done event does.
pub(super) fn rewind(tx: &Transaction<'_>, session: &str, cut: i64) -> Result<()> {
    tx.execute(
        "DELETE FROM turn_reviews WHERE session=?1 AND (completed>=?2 OR
         (completed IS NULL AND NOT EXISTS (
            SELECT 1 FROM events WHERE session=?1 AND seq>turn_reviews.seq AND seq<?2
            AND json_extract(body,'$.type')='done')))",
        params![session, cut],
    )?;
    tx.execute(
        "DELETE FROM turn_review_expired WHERE session=? AND completed>=?",
        params![session, cut],
    )?;
    Ok(())
}

fn preference(db: &Connection, project: &str) -> Result<Preference> {
    Ok(db
        .query_row(
            "SELECT enabled,generation FROM turn_review_projects WHERE project=?",
            [project],
            |r| {
                Ok(Preference {
                    state: if r.get(0)? {
                        State::Enabled
                    } else {
                        State::Disabled
                    },
                    generation: r.get(1)?,
                })
            },
        )
        .optional()?
        .unwrap_or(Preference {
            state: State::Enabled,
            generation: 0,
        }))
}

impl Store {
    pub(crate) fn turn_capture_enabled(&self) -> Result<bool> {
        Ok(self.0.query_row("SELECT enabled FROM turn_review_settings WHERE id=1", [], |r| r.get(0))?)
    }

    pub(crate) fn set_turn_capture(&mut self, enabled: bool) -> Result<()> {
        let tx = self.0.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE turn_review_settings SET enabled=?1 WHERE id=1 AND enabled<>?1", [enabled])? > 0 {
            // Invalidate unpublished work in the same transaction. A late worker
            // cannot publish after a quick disable/enable cycle.
            if !enabled {
                tx.execute("DELETE FROM turn_reviews WHERE completed IS NULL", [])?;
            }
            tx.execute("UPDATE turn_review_revision SET revision=revision+1", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn saved_review_project(&self, session: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row(
                "SELECT project FROM (
                SELECT project,seq FROM turn_reviews WHERE session=?1
                UNION ALL SELECT project,seq FROM turn_review_expired WHERE session=?1
             ) ORDER BY seq DESC LIMIT 1",
                [session],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub(crate) fn review_preference(&self, project: &str) -> Result<Preference> {
        preference(&self.0, project)
    }

    pub(crate) fn configure_review(&mut self, project: &str, event: Event) -> Result<Preference> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut current = preference(&tx, project)?;
        match step(&mut current.state, event) {
            Effect::None => return Ok(current),
            Effect::Save => {}
            Effect::Cancel => {
                tx.execute(
                    "DELETE FROM turn_reviews WHERE project=? AND completed IS NULL",
                    [project],
                )?;
            }
            Effect::Clear => {
                tx.execute("DELETE FROM turn_reviews WHERE project=?", [project])?;
                tx.execute("DELETE FROM turn_review_expired WHERE project=?", [project])?;
            }
        }
        current.generation += 1;
        tx.execute("UPDATE turn_review_revision SET revision=revision+1", [])?;
        tx.execute(
            "INSERT INTO turn_review_projects(project,generation,enabled) VALUES(?,?,?)
             ON CONFLICT(project) DO UPDATE SET generation=excluded.generation,enabled=excluded.enabled",
            params![project, current.generation, current.state == State::Enabled],
        )?;
        tx.commit()?;
        Ok(current)
    }

    pub(crate) fn reserve_review(&self, capture: &Capture) -> Result<bool> {
        Ok(self.0.execute(
            "INSERT INTO turn_reviews(seq,session,project)
             SELECT e.seq,e.session,?3 FROM events e
             LEFT JOIN turn_review_projects p ON p.project=?3
             WHERE e.session=?1 AND e.seq=?2 AND json_extract(e.body,'$.type') IN ('user','turnResumed')
               AND coalesce(p.enabled,1)=1 AND coalesce(p.generation,0)=?4
               AND (SELECT enabled FROM turn_review_settings WHERE id=1)=1
               AND NOT EXISTS(SELECT 1 FROM turn_review_expired WHERE seq=e.seq)
             ON CONFLICT(seq) DO NOTHING",
            params![capture.key.session, capture.key.seq, capture.project, capture.generation],
        )? == 1)
    }

    /// Use the same exclusive upper bound for both the picker and individual reads.
    pub(crate) fn review_end(&self, session: &str) -> Result<i64> {
        self.boundary(session)?.map_or(Ok(i64::MAX), |message| {
            super::rewind::prompt_seq(&self.0, session, &message)
        })
    }
}

/// Publish together with the per-file payloads. The done event orders turns even
/// when compression workers finish in a different order.
fn publish(
    tx: &Transaction<'_>,
    capture: &Capture,
    done_seq: i64,
    outcome: Outcome,
    overlap: bool,
    bytes: u64,
) -> Result<bool> {
    Ok(tx.execute(
        "UPDATE turn_reviews SET completed=?5,outcome=?6,overlap=?7,bytes=?8
         WHERE session=?1 AND seq=?2 AND project=?3 AND completed IS NULL
           AND EXISTS(SELECT 1 FROM events WHERE session=?1 AND seq=?5
                      AND json_extract(body,'$.type')='done')
           AND coalesce((SELECT generation FROM turn_review_projects WHERE project=?3),0)=?4",
        params![
            capture.key.session,
            capture.key.seq,
            capture.project,
            capture.generation,
            done_seq,
            serde_json::to_string(&outcome)?,
            overlap,
            bytes
        ],
    )? == 1)
}

/// Keep a bounded reference for recently evicted turns. Missing legacy rows
/// carry no evidence of capture and must never be reported as expired.
fn expire(tx: &Transaction<'_>, seq: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO turn_review_expired(seq,session,project,completed)
         SELECT seq,session,project,completed FROM turn_reviews WHERE seq=? AND completed IS NOT NULL",
        [seq],
    )?;
    tx.execute(
        "DELETE FROM turn_review_expired WHERE seq IN (
            SELECT seq FROM turn_review_expired WHERE session=(SELECT session FROM turn_reviews WHERE seq=?)
            ORDER BY completed DESC,seq DESC LIMIT -1 OFFSET ?)",
        params![seq, MAX_TURNS],
    )?;
    tx.execute(
        "DELETE FROM turn_reviews WHERE seq=? AND completed IS NOT NULL",
        [seq],
    )?;
    Ok(())
}
