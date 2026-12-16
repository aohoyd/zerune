# How Review reads a diff and attaches a finding

Review combines two inputs: a diff document describing the selected comparison, and stored findings owned by the session. A change of base replaces the comparison. The same finding can then move between an inline annotation and a file-level row.

## From Git output to pixels

1. **Fetch one comparison.** On a supported local desktop checkout, Branch changes resolves the chosen ref and computes its merge base with HEAD. Git compares that commit with the working copy. A temporary copy of the index marks nonignored untracked paths intent-to-add, so they appear alongside tracked edits while the user's staged contents stay intact. The server-backed path reads `GET /api/vcs/diff` for working or branch changes, and `GET /api/session/{id}/diff` for last-turn changes. [Native Git provider](../features/review/src/branch/git.rs) · [Server reads](../crates/opencode-code-view/src/data/review.rs)
2. **Decode files, then hunks.** The native provider pairs Git's NUL-delimited raw paths and statuses with each file's patch and emits rows shaped like `{file, status, patch}`. The shared Rust parser accepts these rows and server rows. For a patch starting with `@@`, it supplies the old and new file headers, then calls Rune Kit's unified-diff parser. A header such as `@@ -10,2 +10,3 @@` establishes the starting coordinates and lengths on each side. Context advances both line numbers, removal advances the old side, and addition advances the new side. A valid file entry can survive with zero text hunks, as with a binary change. [Row decoding](../features/review/src/branch/git.rs) · [FileDiff construction](../crates/opencode-code-view/src/data/review.rs)
3. **Render a prepared document.** Rust prepares the file tree, counts, active file, and diff document. The JavaScript panel reads metadata to build its sidebar and passes the document and annotations to the native `ui.diffView` for unified or split display. Hosted review can instead provide the selected file's patch through `Diff.FromPatch`. [Panel](../plugins/review/panel.js) · [Hosted request adapter](../plugins/review/ext_requests.js)

## Which API to use

| Caller | Interface | Purpose |
|---|---|---|
| An agent | MCP `open_diff`, `add_review_comment` | Open the panel or record one finding. Opening a diff returns view metadata. |
| Another GUI plugin | `review.changes` contract | Read file summaries and kinds, open or focus a file, create a file comment, or reveal an existing thread by ID. |
| A session details consumer | `review.details.view(sid)`, `retry(sid)` | Observe load status, ready rows, and version, or retry a failed read. |
| The Review panel | Host `Diff` and `Comments` services | Open the session document, choose a source/base, inspect files and totals, list or create findings, and resolve them. |

The public MCP mode for working changes is `uncommitted`; the plugin translates that to the document source `git`. The plugin contract's `diffs(sid)` returns file summaries. Consumers needing a rendered patch use the diff document. [Tool and contract definitions](../plugins/review/init.js) · [Host service reference](../crates/opencode-plugin-spec/docs/api.md)

## One call to add_review_comment

For a local branch or working tree with no hosted snapshot selected, omit `review`. Rune uses the session that invoked the tool, even with Review closed. For an inline finding, supply a repository-relative path, the side (`old` or `new`) and a one-based `startLine`. The inclusive `endLine` defaults to `startLine`. This example comments on an unchanged caller.

```json
{
  "severity": "warning",
  "body": "The caller discards the save error.",
  "placement": {
    "kind": "inline",
    "path": "src/caller.rs",
    "side": "new",
    "startLine": 42
  }
}
```

For local inline findings, you can include the exact selected lines in `placement.excerpt` (up to 128 lines and 16 KiB). Otherwise Rune tries to capture the lines and source version from the loaded document or a background read of the requested side. If the source is unavailable, Rune still saves the original location. [Source capture](../apps/desktop/src/plugin_host/services/comments/reviews/local/capture.rs)

For a hosted review, pass the selected snapshot's exact `review` reference. Rune rejects stale or mismatched snapshot references. To target a local review while a hosted snapshot is selected, pass the local comparison's `owner` as `review`. Rune checks the server, session and repository, so changing the comparison base leaves the local reference valid.

The plugin calls `Comments.ReviewAddAsync` using the invocation's session ID. The host checks ownership and validates the placement. Local reviews accept general, whole-file, or line-range findings anywhere in the repository. Hosted reviews validate a pinned snapshot and accept general findings or an inline range inside a single hunk. The result is a persisted comment ID, returned as `{id}`. Local agent engines deliver the request through the sidecar to the same host validation. Posting a hosted comment to the forge is a separate user action. [MCP tool](../plugins/review/ext_findings.js) · [Host validation](../apps/desktop/src/plugin_host/services/comments/reviews.rs) · [Sidecar delivery](../apps/desktop/src/session/agents/review_findings.rs)

## Local comments in Files and Review

Files and Review share one saved comment ID. You can use the gutter in either view, including on unchanged files and lines outside diff hunks. Rune converts paths relative to the session folder into repository paths. After a source change, a comment follows its excerpt only if the entire excerpt matches exactly once on the original side. Otherwise the file shows the original location and any saved excerpt. Deleted lines stay on the old side in Review. Files shows those comments under the file. [Location matching](../crates/opencode-code-view/src/notes/location.rs)

Each new user comment adds one composer card with the same ID. Edits update the attached card. Sending or detaching it leaves the comment open. A failed send restores the card in the original session. Agent findings create no cards. **Resolve** in either view removes the comment from both open lists. [Composer delivery](../apps/desktop/src/session/composer/line_comments/local.rs)

The number beside the Review comment icon counts each open ID once, including general, whole-file and unmatched comments. Click the icon in either reading mode to filter **Continuous** view to comments, even when the count is zero. General comments appear first. The tree lists only files. Unchanged files with comments appear there without affecting diff totals. Click again for the full continuous view or choose **Single file** to clear the filter. [Comment grouping](../plugins/review/local_comments.js) · [Reading modes](../plugins/review/continuous.js)
