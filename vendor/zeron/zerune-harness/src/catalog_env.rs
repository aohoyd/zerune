use std::collections::{BTreeMap, HashMap};
use std::sync::{OnceLock, PoisonError, RwLock};

use sha2::{Digest, Sha256};
use zerune_proto::HarnessId;

fn table() -> &'static RwLock<HashMap<HarnessId, BTreeMap<String, String>>> {
    static TABLE: OnceLock<RwLock<HashMap<HarnessId, BTreeMap<String, String>>>> = OnceLock::new();
    TABLE.get_or_init(Default::default)
}

pub fn set(harness: HarnessId, env: BTreeMap<String, String>) -> bool {
    let mut table = table().write().unwrap_or_else(PoisonError::into_inner);
    if env.is_empty() {
        return table.remove(&harness).is_some();
    }
    table.insert(harness, env.clone()) != Some(env)
}

pub fn get(harness: HarnessId) -> BTreeMap<String, String> {
    table()
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&harness)
        .cloned()
        .unwrap_or_default()
}

pub(crate) fn hash_into(hash: &mut Sha256, harness: HarnessId) {
    for (key, value) in get(harness) {
        for part in [key.as_bytes(), value.as_bytes()] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
}
