//! Indexed rows cascade with their owning review. A transaction publishes all
//! files and runs retention, so a crash can leave only an empty reservation.
use super::{Capture, Key, MAX_TURNS, Omission, Outcome, Store, Totals, expire, publish};
use anyhow::{Context, Result, ensure};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::io::Write;

const ZLIB_V1: i64 = 1;
const BUDGET: u64 = 256 << 20;
pub(crate) const MAX_FILES: usize = 4096;
const MAX_METADATA: usize = 1 << 20;
const MAX_PATCH: usize = 9 << 20;
const MAX_DOCUMENT: usize = 16 << 20;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Change {
    Added,
    Deleted,
    Modified,
    Renamed,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Metadata {
    pub file: String,
    pub old_path: Option<String>,
    pub status: Change,
    pub old_mode: u32,
    pub new_mode: u32,
    pub additions: u32,
    pub deletions: u32,
    pub omission: Option<Omission>,
}

pub(crate) struct File {
    pub meta: Metadata,
    decoded: usize,
    compressed: Box<[u8]>,
}

pub(crate) struct Document {
    pub project: String,
    pub generation: i64,
    pub completed: i64,
    pub files: Vec<File>,
}

impl File {
    pub(crate) fn encode(meta: Metadata, patch: &[u8]) -> Result<Self> {
        if meta.omission.is_some() {
            return Ok(Self {
                meta,
                decoded: 0,
                compressed: Box::default(),
            });
        }
        ensure!(
            !patch.is_empty() && patch.len() <= MAX_PATCH,
            "invalid patch length"
        );
        let mut writer = ZlibEncoder::new(Vec::new(), Compression::fast());
        writer.write_all(patch)?;
        Ok(Self {
            meta,
            decoded: patch.len(),
            compressed: writer.finish()?.into_boxed_slice(),
        })
    }

    /// The bridge owns a bounded compressed copy, independent of later eviction.
    pub(crate) fn patch(&self) -> Result<Option<String>> {
        if self.meta.omission.is_some() {
            return Ok(None);
        }
        ensure!(
            (1..=MAX_PATCH).contains(&self.decoded),
            "invalid patch length"
        );
        let mut bytes = vec![0; self.decoded + 1];
        let mut decoder = Decompress::new(true);
        let status = decoder.decompress(&self.compressed, &mut bytes, FlushDecompress::Finish)?;
        ensure!(
            status == Status::StreamEnd
                && decoder.total_in() == self.compressed.len() as u64
                && decoder.total_out() == self.decoded as u64,
            "invalid review patch"
        );
        bytes.truncate(self.decoded);
        Ok(Some(String::from_utf8(bytes)?))
    }
}

fn retain_chat(tx: &Transaction<'_>, session: &str) -> Result<()> {
    let mut excess = tx.prepare(
        "SELECT seq FROM turn_reviews WHERE completed IS NOT NULL AND session=?
         ORDER BY completed DESC,seq DESC LIMIT 1 OFFSET ?",
    )?;
    while let Some(seq) = excess
        .query_row(params![session, MAX_TURNS], |r| r.get(0))
        .optional()?
    {
        expire(tx, seq)?;
    }
    Ok(())
}

fn retain_global(tx: &Transaction<'_>) -> Result<()> {
    let mut total: u64 =
        tx.query_row("SELECT coalesce(sum(bytes),0) FROM turn_reviews", [], |r| {
            r.get(0)
        })?;
    while total > BUDGET {
        let (seq, bytes): (i64, u64) = tx.query_row(
            "SELECT seq,bytes FROM turn_reviews WHERE completed IS NOT NULL
             ORDER BY completed,seq LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        expire(tx, seq)?;
        total -= bytes;
    }
    Ok(())
}

fn prepare(files: Option<&[File]>) -> Result<(Outcome, u64, Vec<String>)> {
    let unavailable = (Outcome::Unavailable, 0, Vec::new());
    let files = match files {
        None => return Ok(unavailable),
        Some([]) => return Ok((Outcome::Empty, 0, Vec::new())),
        Some(files) if files.len() > MAX_FILES => return Ok(unavailable),
        Some(files) => files,
    };
    let mut metas = Vec::with_capacity(files.len());
    let mut totals = Totals::default();
    let mut metadata = 0;
    let mut bytes = 0;
    let mut decoded = 0;
    for file in files {
        let meta = serde_json::to_string(&file.meta)?;
        metadata += meta.len();
        bytes += file.compressed.len() as u64;
        decoded += file.decoded;
        if metadata > MAX_METADATA
            || decoded > MAX_DOCUMENT
            || bytes > BUDGET.min(MAX_DOCUMENT as u64)
        {
            return Ok(unavailable);
        }
        metas.push(meta);
        totals.files += 1;
        totals.additions += file.meta.additions;
        totals.deletions += file.meta.deletions;
    }
    Ok((Outcome::Changed(totals), bytes, metas))
}

impl Store {
    /// Called only by the daemon holding the owner lock. Other clients can
    /// open independent connections while a worker has an active reservation.
    pub(crate) fn recover_reviews(&mut self) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE turn_reviews SET outcome=?1,completed=coalesce((
                SELECT e.seq FROM events e WHERE e.session=turn_reviews.session AND e.seq>turn_reviews.seq
                AND json_extract(e.body,'$.type')='done' ORDER BY e.seq LIMIT 1
             ),seq) WHERE completed IS NULL",
            [serde_json::to_string(&Outcome::Unavailable)?],
        )?;
        while let Some(session) = tx
            .query_row(
                "SELECT session FROM turn_reviews WHERE completed IS NOT NULL
             GROUP BY session HAVING count(*)>? LIMIT 1",
                [MAX_TURNS],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            retain_chat(&tx, &session)?;
        }
        retain_global(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Compression and serialization finish before acquiring the writer lock.
    pub(crate) fn publish_review(
        &mut self,
        capture: &Capture,
        done_seq: i64,
        overlap: bool,
        files: Option<Vec<File>>,
    ) -> Result<bool> {
        let (outcome, bytes, metas) = prepare(files.as_deref())?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !publish(&tx, capture, done_seq, outcome, overlap, bytes)? {
            return Ok(false);
        }
        if let Some(files) = &files {
            let mut insert = tx.prepare(
                "INSERT INTO turn_review_files(seq,ordinal,meta,codec,decoded,patch) VALUES(?,?,?,?,?,?)"
            )?;
            for (ordinal, (file, meta)) in files.iter().zip(metas).enumerate() {
                insert.execute(params![
                    capture.key.seq,
                    ordinal,
                    meta,
                    ZLIB_V1,
                    file.decoded,
                    &*file.compressed
                ])?;
            }
        }
        retain_chat(&tx, &capture.key.session)?;
        retain_global(&tx)?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn open_review(&self, key: &Key) -> Result<Option<Document>> {
        let tx = self.0.unchecked_transaction()?;
        let end = self.review_end(&key.session)?;
        if key.seq >= end {
            return Ok(None);
        }
        let Some((project, generation, outcome, bytes, completed)) = tx
            .query_row(
                "SELECT t.project,coalesce(p.generation,0),t.outcome,t.bytes,t.completed FROM turn_reviews t
             LEFT JOIN turn_review_projects p ON p.project=t.project
             WHERE t.session=? AND t.seq=? AND t.completed<?",
                params![key.session, key.seq, end],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, usize>(3)?,
                        r.get(4)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let Outcome::Changed(totals) = serde_json::from_str(&outcome)? else {
            return Ok(None);
        };
        let count = totals.files as usize;
        ensure!(
            (1..=MAX_FILES).contains(&count) && bytes <= MAX_DOCUMENT,
            "invalid review size"
        );
        let mut stmt = tx.prepare(
            "SELECT ordinal,codec,decoded,meta,patch FROM turn_review_files
             WHERE seq=? AND length(patch)<=? AND length(CAST(meta AS BLOB))<=?
             ORDER BY ordinal",
        )?;
        let mut rows = stmt.query(params![key.seq, bytes, MAX_METADATA])?;
        let mut files = Vec::with_capacity(count);
        let mut remaining = bytes;
        let mut metadata = MAX_METADATA;
        let mut budget = MAX_DOCUMENT;
        while let Some(row) = rows.next()? {
            let decoded = row.get::<_, usize>(2)?;
            ensure!(
                files.len() < count
                    && row.get::<_, usize>(0)? == files.len()
                    && row.get::<_, i64>(1)? == ZLIB_V1
                    && decoded <= MAX_PATCH,
                "invalid review entry"
            );
            let json = row.get_ref(3)?.as_str()?;
            let data = row.get_ref(4)?.as_blob()?;
            metadata = metadata
                .checked_sub(json.len())
                .context("review metadata too large")?;
            remaining = remaining
                .checked_sub(data.len())
                .context("review exceeds stored length")?;
            budget = budget.checked_sub(decoded).context("review too large")?;
            let meta: Metadata = serde_json::from_str(json)?;
            ensure!(
                meta.omission.is_some() == data.is_empty() && (decoded == 0) == data.is_empty(),
                "missing patch"
            );
            files.push(File {
                meta,
                decoded,
                compressed: data.into(),
            });
        }
        ensure!(files.len() == count && remaining == 0, "incomplete review");
        Ok(Some(Document {
            project,
            generation,
            completed,
            files,
        }))
    }
}
