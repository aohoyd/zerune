//! One Git walk emits raw paths, counts and full-context patches in matching
//! order. Keep the patch bytes intact, including missing-newline markers.
use super::capture::Comparison;
use crate::store::turn_review::{
    Omission,
    payload::{Change, File, MAX_FILES, Metadata},
};
use anyhow::{Context, Result, ensure};
use std::time::{Duration, Instant};

const MAX_OUTPUT: usize = 16 << 20;
const TIMEOUT: Duration = Duration::from_secs(12);

pub(crate) fn compare(comparison: Comparison) -> Result<Vec<File>> {
    let deadline = Instant::now() + TIMEOUT;
    let Comparison { git, before, after } = comparison;
    if before.id == after.id {
        return Ok(Vec::new());
    }
    let raw = git.run(
        &[
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--find-renames",
            "-l200",
            "--raw",
            "--numstat",
            "--patch",
            // More lines than bytes in a captured file. Git doubles this
            // value internally, including on Windows with 32-bit long.
            "--unified=3000000",
            "-z",
            &before.id,
            &after.id,
            "--",
        ],
        &[],
        MAX_OUTPUT,
        deadline,
    )?;
    drop(git);
    let mut data = raw.as_slice();
    let mut files = Vec::new();
    while data.starts_with(b":") {
        ensure!(files.len() < MAX_FILES, "too many changed files");
        let mut fields = std::str::from_utf8(record(&mut data)?)?[1..].split_ascii_whitespace();
        let old_mode = fields.next().context("missing old mode")?.parse()?;
        let new_mode = fields.next().context("missing new mode")?.parse()?;
        let status = match fields.nth(2).and_then(|s| s.as_bytes().first()) {
            Some(b'A') => Change::Added,
            Some(b'D') => Change::Deleted,
            Some(b'M') => Change::Modified,
            Some(b'R') => Change::Renamed,
            _ => anyhow::bail!("unexpected Git status"),
        };
        let old = record(&mut data)?;
        let new = if matches!(status, Change::Renamed) {
            record(&mut data)?
        } else {
            old
        };
        let omission = if before.oversized.contains(old) || after.oversized.contains(new) {
            Some(Omission::Oversized)
        } else if std::str::from_utf8(old).is_err() || std::str::from_utf8(new).is_err() {
            Some(Omission::Unsupported)
        } else {
            None
        };
        files.push(Metadata {
            file: display(new),
            old_path: (!matches!(status, Change::Added)).then(|| display(old)),
            old_mode,
            new_mode,
            status,
            additions: 0,
            deletions: 0,
            omission,
        });
    }
    ensure!(!files.is_empty(), "missing tree differences");
    for meta in &mut files {
        let stat = record(&mut data)?;
        let mut fields = stat.splitn(3, |b| *b == b'\t');
        let added = fields.next().context("missing additions")?;
        let removed = fields.next().context("missing deletions")?;
        if fields.next().context("missing path")?.is_empty() {
            // In -z mode Git emits a separate pair of paths for a rename.
            record(&mut data)?;
            record(&mut data)?;
        }
        if added == b"-" && removed == b"-" {
            meta.omission.get_or_insert(Omission::Binary);
        } else {
            meta.additions = std::str::from_utf8(added)?.parse()?;
            meta.deletions = std::str::from_utf8(removed)?.parse()?;
        }
    }
    ensure!(record(&mut data)?.is_empty(), "missing patch separator");
    // A real content line always starts with a context, addition or deletion
    // prefix. The Git header therefore remains unambiguous inside arbitrary text.
    let mut starts = data
        .split_inclusive(|b| *b == b'\n')
        .scan(0usize, |offset, line| {
            let at = *offset;
            *offset += line.len();
            Some(line.starts_with(b"diff --git ").then_some(at))
        })
        .flatten()
        .chain(std::iter::once(data.len()));
    ensure!(starts.next() == Some(0), "missing first patch");
    let mut output = Vec::with_capacity(files.len());
    let mut start = 0;
    for mut meta in files {
        ensure!(Instant::now() < deadline, "comparison timed out");
        let end = starts.next().context("missing file patch")?;
        let patch = &data[start..end];
        if meta.omission.is_none() && (patch.contains(&0) || std::str::from_utf8(patch).is_err()) {
            meta.omission = Some(Omission::Binary);
        }
        output.push(File::encode(meta, patch)?);
        start = end;
    }
    ensure!(start == data.len(), "unexpected file patch");
    Ok(output)
}

fn record<'a>(data: &mut &'a [u8]) -> Result<&'a [u8]> {
    let end = data
        .iter()
        .position(|b| *b == 0)
        .context("incomplete Git output")?;
    let (value, rest) = data.split_at(end);
    *data = &rest[1..];
    Ok(value)
}

fn display(path: &[u8]) -> String {
    match std::str::from_utf8(path) {
        Ok(text) => text.to_owned(),
        Err(_) => path.escape_ascii().to_string(),
    }
}
