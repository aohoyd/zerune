# Shared review comments in Files and Review

> **Execution:** use `/planning:execute` to implement this plan task-by-task with fresh subagents.

**Goal:** Show each local comment at its source location in Files and Review, and attach each new user comment to the next prompt once.

**Architecture:** Keep one durable record in the local review store. Files and Review locate it in the source they display. The composer uses the same ID for a removable attachment with a separate delivery lifecycle.

**Tech Stack:** Rust, Rune, Rune Kit, Psychoscript CommonJS plugins

**Design:** [docs/plans/2026-12-15-shared-review-comments-design.md](2026-12-15-shared-review-comments-design.md)

**Base:** dev@d32253434

## Overview

A user or agent can comment on `main.go:92` before anyone opens Review. Files shows the comment immediately. Review includes the file even when the comparison has no changes. Moving the code moves the displayed comment when the match is clear.

The existing Review header comment icon shows the open count beside it. One click opens the filtered continuous view. General comments appear first and have no row in the file tree.

## Context (from discovery)

- `features/annotations/src/line_comments/cards.rs` adds a draft and a composer card. Immediate send removes the draft. Ordinary send clears the session list in `apps/desktop/src/session/inbox/send.rs`.
- `features/annotations/src/line_comments/review.rs` already stores local comments by server, session and repository. A lookup by ID can include a resolved record.
- `apps/desktop/src/plugin_host/services/comments/reviews/local.rs` tries to capture missing excerpts from a loaded diff. Without an excerpt, the current projection can lose the inline position.
- `plugins/review/continuous.js` disables the icon in Single file and ignores that toggle. `plugins/review/panel.js` caches the toolbar and can skip the document when only general comments exist.

## Development Approach

- **Testing approach:** Build and inspect the live app. AGENTS.md prohibits writing or running tests. Use an existing story or `--fixture` where helpful.
- Finish each task before starting the next. Keep fork policy in feature-owned modules and limit upstream changes to wiring. Cite the corresponding official source in comments where behavior changes.
- Preserve stored keys, existing drafts, tool names, hosted snapshots and other embedders. Keep the current shortcuts and gutter gestures.
- Update this plan if scope changes. Record any checks the environment prevents.

## Testing Strategy

Build with `scripts/dev-fast.sh` and use `--plugin-hot` for plugin work. Inspect both creation directions in a local session, then switch sessions and reopen the first. Use a disposable working tree for source edits. The main session handles live interactions. Keep actual sends in a local session intended for verification.

## Progress Tracking

Mark completed steps with `[x]`. Prefix new work with ➕ and blockers with ⚠️. Update the checkpoint at task boundaries and on pause.

## Execution checkpoint

- Plan — docs/plans/2026-12-15-shared-review-comments.md. Base, start and HEAD — dev@d32253434.
- Initial changes — only this plan and its design, both untracked. Keep all work uncommitted.
- Decisions — shared ID, separate attachment, unique source match, count beside existing icon. No tests.
- Tasks 1–5 and 7 implemented. Task 6 partial. Both review passes complete. Fixed 5 major and 4 minor findings in phase 1, 5 major in phase 2 and 4 follow-up lint diagnostics. No dismissed findings or design conflicts. Leave the plan active and changes uncommitted pending verification.
- Live on macOS with the isolated fixture — created comments in each view including unchanged Cargo.toml before opening Review, added a second via the Single file gutter, edited, detached and sent a fixture prompt. Verified filtering, sidebar open and closed, counts 2→1→0, cross-view resolution during an edit, reuse of the gutter and rapid session switching. Fixture closed.
- Passed — dev-fast desktop build, knobs and perf-monitor compile, session-view examples, plugin contract, wasm32 compile, web clock (direct commands without PowerShell), git diff --check. Architecture reports 93/94 fields and no file size violations.
- ⚠️ Guardrails 13/14. Unchanged apps/agent-engine/src/codex_* fails folder-shape. Clippy failed all nine groups. No reported diagnostics matched the changed lines. No tests per AGENTS.md.
- Pending live — agent capture, general-only and mixed lists, failed or queued sends, restart, source moves and ambiguity, historical lines, subdirectory paths, large and narrow layouts. Oversized Single file limits native filter candidates to the mounted file. Local read freshness depends on filesystem timestamps. Next action — verify remaining scenarios in a suitable isolated session before archival.

## Solution Overview

The store owns the comment body, placement and resolution. A composer card carries the ID and the prompt payload. Removing a card changes only the next prompt. Resolving a record updates both surfaces and the count. Rendering and navigation use the same location rules so clicking a comment reaches the code shown beside it.

## Technical Details

- Keep the original repository-relative path, side, inclusive one-based range, excerpt and version. Convert session-relative paths at the desktop boundary. Preserve the existing 128-line and 16 KiB excerpt limits.
- Use the original range on a verified version. After an edit, accept only one exact match for the complete excerpt in the relevant source. Never infer uniqueness from the visible hunks alone. Keep original coordinates for fallback and later re-evaluation.
- Keep capture and delivery independent. Model asynchronous work with explicit states, events and a pure transition function. Perform I/O in the caller. Reject stale completions by owner, comment ID and source revision.
- Count distinct open IDs for the displayed owner. Include general, file-level and unmatched comments. Exclude resolved records, even when selected, and never count an attachment twice.

## What Goes Where

The tasks cover application changes, live inspection and documentation. Post-completion lists checks that require an external environment.

## Implementation Steps

### Task 1: Capture a location without opening Review

**Files:**
- Modify: `apps/desktop/src/plugin_host/services/comments/reviews/local.rs`, `apps/desktop/src/plugin_host/services/comments/reviews.rs`
- Modify: `apps/desktop/src/session/agents/review_findings.rs`, `features/annotations/src/line_comments/review.rs`
- Create: `apps/desktop/src/plugin_host/services/comments/reviews/local/capture.rs`

- [x] Trace plugin and agent journal entry points to the common local write. Preserve owner checks, caller IDs and retries. Leave hosted validation intact.
- [x] Capture the selected source from the loaded file or correct diff side. For location-only input, use an owner-scoped, bounded asynchronous read of the corresponding source. Never substitute working-tree text for deleted lines.
- [x] Validate path, range and supplied excerpt. Reuse trusted workspace reads and path protections. Preserve a valid finding with its original location if source is unavailable. Never bind a later unrelated edit to an empty excerpt.
- [x] Finish capture before insertion or add a guarded placement edit in `features/annotations/src/line_comments/review/sync.rs`. Duplicate inserts cannot update a location. Preserve concurrent edits and resolution. Acknowledge journal entries only after persistence of the record or fallback.
- [x] Deliver capture results through the store’s change and persistence paths. Keep the operation independent of panel visibility and reject stale results.
- [ ] Build and inspect an agent finding on an unchanged file with Review closed. Check that the supplied location survives unavailable source and a session switch.

### Task 2: Share location matching across views

**Files:**
- Create: `features/annotations/src/line_comments/review/location.rs`
- Modify: `features/annotations/src/line_comments/review.rs`, `apps/desktop/src/plugin_host/services/comments/reviews/local.rs`
- Modify: `features/review/src/context.rs`, `plugins/review/local_comments.js`

- [x] Put the pure match decision in the annotations feature. Pass source data through the desktop host. Keep Review independent of the annotations crate and reuse its source windows.
- [x] Return explicit pending, matched or unplaced results. Normalize line endings. Preserve the source side, file rename information and original placement.
- [x] Use the shared decision for diff annotations, continuous context and navigation. Replace the independent JavaScript excerpt search in `jump` with the same resolved destination or a file-level fallback.
- [x] Recompute on document or comment revision changes. Keep scans off the frame path. Avoid repeatedly reading a file for each comment.
- [ ] Inspect a moved range, duplicate excerpt, changed text and old-side deletion. Confirm that ambiguous records remain readable under the file.

### Task 3: Separate composer delivery from comment lifetime

**Files:**
- Modify: `features/annotations/src/line_comments/cards.rs`, `features/annotations/src/line_comments/mod.rs`, `features/annotations/src/line_comments/saved.rs`
- Modify: `apps/desktop/src/session/composer/line_comments.rs`, `apps/desktop/src/plugin_host/services/comments.rs`
- Create: `apps/desktop/src/session/composer/line_comments/local.rs`
- Inspect send and restore callers: `apps/desktop/src/session/inbox/send.rs`, `apps/desktop/src/session/inbox/queue/mod.rs`, `apps/desktop/src/session/inbox/send_failed/mod.rs`, `apps/desktop/src/session/agents/attachments.rs`

- [x] Route local gutter submissions and local user additions through one durable write. Use FileComment for paths and NoteComment for general comments. Preserve the ID and keep local receipts separate from hosted delivery in review_send.rs and saved::accepted. Keep plugin draft APIs and host defaults compatible.
- [x] Preserve selection ranges and mixed-side previews. When a selection spans both sides, retain both endpoints in the preview and use a file fallback if no single side can represent it.
- [x] Keep edits in sync by ID. Attach new user comments once. Agent records and restored durable records must never create unsolicited cards.
- [x] Handle detach, ordinary send, immediate send, queue acceptance and failure through existing delivery events. Clear only the attachment on success. Restore at most one card to the originating session on failure.
- [x] Reconcile saved drafts by ID on load. Preserve unsent cards and avoid double insertion after restart. Keep legacy drafts without durable counterparts usable.
- [ ] Inspect add, edit, detach, send, retry and reload. Confirm the same comment survives every delivery path and stays out of the following prompt.

### Task 4: Display and resolve shared comments in Files and Review

**Files:**
- Modify: `features/annotations/src/line_comments/host.rs`, `apps/desktop/src/plugin_host/native/files.rs`, `apps/desktop/src/plugin_host/native/tree.rs`
- Modify: `crates/opencode-code-view/src/file/view.rs`, `plugins/review/local_comments.js`, `plugins/review/continuous.js`
- Create: `apps/desktop/src/session/composer/line_comments/projection.rs`

- Wire Single file through `plugins/review/panel.js`. Inspect `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs` for duplicate draft rows.

- [x] Feed open local records for the displayed session and file into the existing notes renderer. Keep app-specific storage and ownership outside the shared viewer.
- [x] Display one inline comment per ID and preserve separate comments on the same line. Place file-level and unmatched notes under the file with the original location and available excerpt.
- [x] Include unchanged files and lines outside hunks in Review. In Single file mode, show source context for a matched comment even when the file has no diff. Keep the gutter active there. Resolving must never reveal an underlying draft. Keep deleted text on its original side.
- [x] Route Resolve from either view to the same record. Invalidate affected file layouts, Review rows and the count. Preserve selection, scroll and focus on unrelated updates.
- [x] Inspect both directions with Review initially closed. Resolve from each surface and verify that the other view updates without reopening it.

### Task 5: Update the existing Review header icon and file tree

**Files:**
- Modify: `plugins/review/continuous.js`, `plugins/review/local_comments.js`, `plugins/review/workflow.js`, `plugins/review/panel.js`

- [x] Build one open list by ID for annotations, filtered paths, footer and header. Include unpaired legacy drafts once. Pass the count into the toolbar cache key so it updates even when the file list stays fixed.
- [x] Put the number beside the existing `review-show-comments` icon, including zero. Keep its tooltip, accessible name and pressed state. Add no visible text label or second button.
- [x] Change `step` so one click from Single file or Continuous selects filtered Continuous in one update. A second click stays in Continuous and clears the filter. Choosing Single file also clears the filter.
- [x] Remove the general tree row and its obsolete selection path. Render open general comments first in Comments. Keep file-only entries, filtering, arrows and displayed order consistent.
- [x] Handle general-only and empty lists before the no-changes fallback. Keep general notes reachable by ID. Preserve hosted controls.
- [x] Inspect zero, one and several comments with the sidebar open and closed. Confirm the icon stays enabled, and resolving the last item leaves an empty filtered view.

### Task 6: Verify acceptance criteria

**Files:**
- Update results in `docs/plans/2026-12-15-shared-review-comments.md`.

- [ ] Build and run the desktop app. Start with Review closed. Comment on an unchanged file, open Single file Review, use its gutter to add a second comment there and return to Files. Verify one card per new user comment and no agent card.
- [ ] Inspect successful and failed delivery, detach, restart and session isolation. Confirm a second prompt omits previously sent comments.
- [ ] Move code, duplicate it and remove it. Compare Files, Single file and Continuous. Check a session rooted in a subdirectory and a comparison with deleted lines.
- [ ] With one general and two line comments, confirm the header shows 3 and the tree contains only paths. Resolve one without changing paths. Confirm 2 immediately, then inspect general-only and zero states.
- [ ] Run `scripts/guardrails.sh`, `scripts/clippy.sh`, `cargo check -p session-view --examples` and `pwsh scripts/web.ps1 -Check` separately. Record unavailable tools and failures.
- [ ] Review upstream wiring, file sizes, size locks and memory accounting. Switch tabs rapidly with Alt+Down. Check for stale notes, dormant plugin wakes and stuck spinners. Record any unverified behavior.

### Task 7: [Final] Update documentation

**Files:**
- Modify: `deep-dive/review-diff-and-comment-api-2026-12-10.md`, `apps/agent-engine/README.md`
- Update checkpoint: `docs/plans/2026-12-15-shared-review-comments.md`

- [x] Document local path and range capture with Review closed, original-location fallback, and unchanged hosted requirements.
- [x] Describe the shared ID, composer delivery, resolve behavior, icon count and general comments. Check wording against the running app.
- [x] Record final results and outstanding checks. Leave unrelated edits untouched.

## Post-Completion

If platform-specific inspection is unavailable, list the remaining platform and scenario in the handoff. No hosted service deployment is planned.
