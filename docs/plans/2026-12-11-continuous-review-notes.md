# Continuous review design notes

Continuous is an additional reading mode alongside Single file. The default continuous view includes all changed hunks and unchanged excerpts with comments in source order, including files outside the diff. A single Show comments toggle narrows the view to commented hunks, anchored excerpts and file-level threads. Group results by file and keep file-level comments under their header. For an anchored thread outside a hunk, show the selected range plus three source lines on either side, clipped at file boundaries. Merge overlapping excerpts and show each thread once. General comments stay in Comments. If the matching source revision is unavailable, show the saved anchor and thread.

## Deferred large-diff work

Branch comparison currently collects the entire patch under an 8 MiB read limit and rejects more than 8,192 files (features/review/src/branch/git.rs). Folding rebuilds a flat row index across expanded files (crates/opencode-code-view/src/diff/state.rs). Virtualized painting alone cannot address these costs.

Revisit file metadata discovery separately from patch loading, viewport-prioritized loading, a per-file height index, and bounded disk-backed paging with checkpoints inside a huge hunk. Measure time to first readable hunk, last-file jump latency, folding frame time and private memory on two workloads: thousands of small files and one million-line replacement hunk. Deferred until after the interaction design.
