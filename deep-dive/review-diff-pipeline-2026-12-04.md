# How session Review gets a diff

Baseline `4a955df7` · December 4, 2026 · Mid-level, compact

## What Review opens

Opening Review selected the `review:changes` tab for a **session ID**. The tab's render callback received that ID in `props.sessionId`. On its first render for that session, `panel.doc` read the saved comparison mode and called `Diff:Open({ sessionId = sid, source = stored.mode or "git" })`. It retained the returned `DiffDocument` handle. Selecting a file called `doc:Focus(path)` on that handle. The path identified which file to preview inside the comparison. [Current Psychoscript entry point](../plugins/review/init.js) · [Current panel](../plugins/review/panel.js)

The `open_diff` MCP tool followed the same path. Its caller could specify a mode and a file independently. Omitting the mode kept the session’s selected source. The tool got the session ID and working directory from its invocation context. This let a tool say “show the branch changes for this path” without supplying either file contents or a patch.

## What determines the comparison

The native `Diff:Open` binding translated the source string into Rust's `ChangeMode`. It returned a handle backed by the session's Review state and scheduled the necessary read. The engine resolved the session's directory and live server. If the directory was still unknown, the engine waited for the session listing so the server would receive the correct checkout location. [Luau-to-Rust binding](../apps/desktop/src/plugin_host/native/diff.rs) · [Review engine](../features/review/src/engine.rs)

| UI source | Effective target | Live server request |
|---|---|---|
| Uncommitted changes (`git`) | HEAD to working copy | `GET /api/vcs/diff` with `location[directory]`, `mode=working`, and `untracked=folders` |
| Branch changes (`branch`) | Merge base with the base branch to working copy | Same endpoint and directory with `mode=branch` |
| Last turn (`turn`) | Snapshot comparison for the newest user message in the session | `GET /api/session/{sessionId}/diff` |

This distinction also determines what can be cached together. Two sessions sharing a server and directory can reuse the same working or branch result. The turn result is keyed by server and session ID. Branch information comes from a separate `GET /api/vcs` call. The branch diff request sends the directory and mode, leaving base selection to the server. Likewise, the turn request shown here sends the session ID alone. [Target keys](../features/review/src/lib.rs) · [Request construction](../crates/opencode-code-view/src/data/review.rs)

## Where a patch becomes a view

1. **The server produces patch text.** On the ordinary live path, the desktop receives JSON rows containing a file path, status, patch, and optional additions and deletions. The client source establishes the HTTP contract. The exact VCS commands and the turn comparison's baseline belong to the server implementation.
2. **Rust parses each row.** A complete unified patch goes to `rune_kit::diff::parse`. When the server returns only hunks starting with `@@`, `parse_diff_entry` builds the missing `---` and `+++` headers from the row's path and status. An added file uses `/dev/null` on the old side, and a deletion uses it on the new side. The parser yields a `FileDiff` with paths, status, hunks and lines. When parsing yields no file, an empty-content diff preserves the path and reported status.
3. **Rust prepares both views of the result.** `ChangeList::read` separates untracked folder placeholders, deduplicates files by path and builds per-file metadata. It prefers counts supplied by the server, falling back to parsed counts. The engine builds a directory tree and prepares a diff document off the UI thread. It preserves the previously selected path if available and otherwise picks the first previewable file in server order.
4. **Luau chooses what to draw.** The sidebar uses `doc:Tree()`, the toolbar reads selection and totals, and `ui.diffView` draws a file from the prepared document in split or unified style. Changing display style can reuse the same hunks. Requesting additional unchanged lines can trigger a separate file-content read. [Parser and preparation](../crates/opencode-code-view/src/data/review.rs) · [Current Psychoscript panel](../plugins/review/panel.js)

The baseline also had two independent constructors for plugin-owned diff documents. `Diff:FromPatch(text)` parsed a supplied unified patch directly. `Diff:FromFiles(files)` computed differences from supplied before/after text. Those were already available to plugins calling the native renderer. Session Review itself opened its document through the session-and-source path above. [Custom document constructors](../apps/desktop/src/plugin_host/native/custom_diff.rs)
