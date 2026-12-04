//! Every window uses the same process-wide state cache. Merge each user action with
//! its current row before committing, including actions created from an older card.
use super::{review, saved};
use crate::storage;

pub(super) fn sync(
    revision: Option<u64>,
    changes: Vec<review::sync::Change>,
) -> Option<review::sync::Update> {
    let ns = saved::NAMESPACE;
    let current = revision == Some(storage::revision(ns));
    if changes.is_empty() && current {
        return None;
    }
    // Rune drains each host window's poll on the same UI thread. This read/modify/write
    // completes before a sibling window can apply its next review action.
    let mut wrote = false;
    for change in changes {
        let key = format!("{}{}", saved::REVIEW_PREFIX, change.id);
        let mut row = storage::text(ns, &key).and_then(|v| serde_json::from_str(&v).ok());
        if change.apply(&mut row) {
            wrote = true;
            match row {
                Some(comment) => storage::set_json(ns, &key, &serde_json::json!(comment)),
                None => storage::delete(ns, &key),
            }
        }
    }
    if wrote {
        storage::wake_all();
    }
    let revision = storage::revision(ns);
    if current {
        return Some(review::sync::Update::Current(revision));
    }
    let rows = storage::items(ns)?
        .into_iter()
        .filter_map(|(key, text)| {
            let id = key.strip_prefix(saved::REVIEW_PREFIX)?;
            let c: review::Comment = serde_json::from_str(&text).ok()?;
            (c.id == id).then(|| (c.id.clone(), c))
        })
        .collect();
    Some(review::sync::Update::Reload { revision, rows })
}
