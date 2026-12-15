#![forbid(unsafe_code)]

use std::hash::{BuildHasher, RandomState};

// packages/core/src/util/slug.ts uses a random adjective and noun.
const FIRST: &[&str] = &[
    "amber", "brave", "bright", "calm", "clear", "clever", "cosmic", "crisp", "curious", "eager",
    "gentle", "golden", "happy", "hidden", "lucky", "misty", "neon", "nimble", "quick", "quiet",
    "shiny", "silent", "silver", "stellar", "sunny", "swift", "tidy", "wild", "witty",
];
const LAST: &[&str] = &[
    "badger", "cabin", "canyon", "cedar", "comet", "eagle", "falcon", "fern", "forest", "fox",
    "garden", "harbor", "hawk", "heron", "island", "lake", "maple", "meadow", "moon", "orchid",
    "otter", "panda", "pine", "pixel", "planet", "ridge", "river", "rocket", "star", "tiger",
    "willow", "wolf",
];

/// Start at a random pair and visit each name once so callers can skip occupied branches.
pub fn suggestions() -> impl Iterator<Item = String> {
    let count = FIRST.len() * LAST.len();
    let start = RandomState::new().hash_one("worktree") as usize % count;
    (start..start + count).map(move |index| {
        let index = index % count;
        format!(
            "rune/{}-{}",
            FIRST[index % FIRST.len()],
            LAST[index / FIRST.len()]
        )
    })
}
