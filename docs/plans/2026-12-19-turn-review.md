# Review recent turns in local chats

> **Execution:** use `/planning:execute` to implement this plan task-by-task with fresh subagents.

**Goal:** Let users inspect and quote the changes made during a recent turn in the current local Git chat.

**Architecture:** The agent engine captures temporary Git trees at turn boundaries and keeps compressed full-context diffs in Zerune. Desktop loads summaries first and opens one historical comparison through the bundled Review plugin. The selected turn stays independent of the live branch comparison.

**Tech Stack:** Rust, Tokio, Git CLI, SQLite via rusqlite, compressed per-file patches, Rune and Psychoscript CommonJS.

**Design:** [Approved design](2026-12-19-turn-review-design.md)

**Base:** dev@c7d019cb9

## Overview

Keep Git changes as the default. Add Chat turns to the Review picker and open the same pinned comparison from a changed answer. Include zero-change turns in the picker. Let users attach an exact historical selection to a draft.

Support local desktop chats that the agent engine runs in a Git worktree. The diff covers the worktree during the turn. It can include edits from people, tools and other chats. Flag known overlaps. Leave remote OpenCode behavior, PR/MR pages, file restoration and persistent historical comments outside this change.

## Context (from discovery)

- `plugins/review/panel.js` opens a branch document. `plugins/review/request_document.js` shows how a separate document can share Review controls. Preserve the branch document and its base.
- `features/review/src/branch.rs` sends turn reads to the server. `features/review/src/lib.rs` keys them by server and session. A local historical read needs its own identity.
- `features/review/src/file_text.rs` avoids live file reads for historical text. Preserve this guarantee when expanding context, copying and attaching lines.
- `apps/agent-engine/src/service/queue.rs` separates dispatch from steering. `service/turn.rs` manages running, waiting, stopping and settled turns. `store/rewind.rs` stages a cut before it deletes journal events.
- [Zoes capture](https://github.com/mingo023/zoes/blob/56fbbf73fa2c642f70cad8454476c60672a38f1d/packages/pocketd/internal/checkpoint/checkpoint.go#L152-L217) uses a scratch index. Zerune also isolates object writes and retains only diffs. Never create checkpoint refs in the checkout.

## Development Approach

- **Testing approach:** Follow AGENTS.md. Use compilation and live inspection only. Never write, change or run tests, snapshots, benchmarks or automated UI checks.
- Finish each task before starting the next. Build the affected target after each change. Keep pre-existing edits intact, including the agent-engine dependency changes and Review tree handles.
- Use fff for repository searches. Before changing visible behavior, read the official OpenCode Review and timeline sources for the pinned upstream revision. Cite the applicable source at the integration point.
- Put fork policy in feature-owned modules. Keep host edits to wiring, preserve shared defaults, and use one explicit state enum and transition function per lifecycle. Keep Rust files within 800 lines.
- Update the plan when scope changes. Leave implementation and commits for separate authorization.

## Testing Strategy

Build the standalone engine with `cargo build --locked --manifest-path apps/agent-engine/Cargo.toml --target-dir apps/agent-engine/target`. Update the sidecar lockfile first if dependencies change. Build desktop with `cargo build -p opencode-desktop`. Inspect the live app with `cargo run -p opencode-desktop -- --live` using the rebuilt engine. Use a disposable checkout for edits and a separate app data location for retention and clearing. Record what the environment prevents.

## Progress Tracking

Mark completed items with `[x]`. Prefix new tasks with ➕ and blockers with ⚠️. Update the execution checkpoint at task boundaries and on pause.

## Execution checkpoint

- Plan and base — `docs/plans/2026-12-19-turn-review.md`, dev@c7d019cb9, execution start c7d019cb9, current HEAD c7d019cb9
- Scope — no staged edits at start. Preserve unstaged engine, desktop agent and timeline, opencode-kit, Files and Review changes, untracked vendor/zeron and plugins/file/tree.js. Both planning files started untracked.
- Tasks — Tasks 1–8 implemented. Task 9 partial. Locked engine and dev-fast knobs,stories builds, guardrails 14/14, examples, alloc-sites, wasm via rustup and web-clock passed. Clippy passed 2/9 configurations. Remaining diagnostics include existing lints and missing story symbols. Task 10 documented. Keep this plan active until the open verification items below are resolved.
- Decisions — Review addressed in Task 5. Use bridge-local patch reads and propagate project clears. Preserve the approved limits and no-tests policy. Capture defaults on. Preserve saved showTurnDiffs=false. Git remains the default comparison.
- Sweep — Both phases finished. Phase 1 fixed 7 major and 4 minor findings. Phase 2 fixed 3 major findings. No dismissed or outstanding review findings. Local recovery objects de3d1caa, ab432ac9, 66633abd. Uncommitted. No tests.
- Manual checks — Codex, linked worktree, queue, stop, both historical sides and clearing verified. See observations and open items for pending checks. The temporary app, engine sessions and disposable profiles are closed or removed.

## Solution Overview

1. Capture both sides in a private temporary directory. Reuse existing Git objects for reads. Avoid long-lived dependencies on repository objects.
2. Persist per-file full-context patches and small summaries. After publication, discard the temporary trees. A later checkout, rebase or file edit cannot change a saved diff.
3. Send summaries through the local agent connection. Load historical data only for an explicit selection. Keep the active view independent of eviction. A project clear overrides that lifetime.
4. Use one selection action for the picker and timeline. Preserve the Git base, live file decorations and hosted review state.

## Technical Details

- Identify each turn by engine owner, session and the journal sequence of its initiating user event. A resumed turn needs an unambiguous boundary. Do not rely on provider turn IDs, prompt text or list position. Keep the project preference scoped to the owning project across linked worktrees. Detect overlaps by canonical worktree root.
- Derive previews from the visible local journal. Store a durable outcome for each retained turn. Distinguish a valid empty result, changed files, incomplete capture and an expired payload. Use a bounded eviction marker or journal reference to recognize expired turns. Never infer expiry for pre-feature messages.
- Use separate byte limits for temporary capture, uncompressed reads and compressed storage. **20 turns per chat** includes empty and failed captures. **256 MiB** covers compressed saved diffs across projects. Evict whole turns oldest first by completion order with a deterministic tie-breaker. Measure temporary space separately.
- Pin a bounded, independently owned copy for the open comparison. Decompress only the required files off the UI thread. Scope replies by owner, session, turn, request identity and project generation. Reject late replies after navigation, clear, rewind or reconnect.
- Record a known overlap when capture intervals intersect in one worktree. A warning means attribution is uncertain. Keep all observed paths. A branch switch or pull during a turn can also affect the result.

## What Goes Where

The tasks cover application code, live verification and documentation. Record unavailable hosts or credentials under Post-Completion. No deployment or provider changes are required.

## Implementation Steps

### Task 1: Define the local turn record and project preference

**Files:**
- Create: `apps/agent-engine/src/store/turn_review.rs`
- Modify: `apps/agent-engine/src/store.rs`, `apps/agent-engine/src/store/rewind.rs`, `apps/agent-engine/src/store/fork.rs`

- [x] Define the turn key, capture outcome, totals, overlap and file omission reasons. Add an additive SQLite migration and indexes for session order, project clear and oldest-first eviction.
- [x] Bind each record to its owning journal event. Hide staged rewind tails, restore visibility on Undo and release records on committed cuts or deletion. Keep forks independent.
- [x] Default capture to enabled for eligible projects. Persist disable and clear decisions with a generation that invalidates older writes. Keep ordinary messages and settings intact.
- [x] Build the sidecar. Inspect opening an existing local chat and a new one without altering old history. A disposable chat reopened after engine restart.

### Task 2: Capture a bounded worktree in isolation

**Files:**
- Create: `apps/agent-engine/src/turn_review/mod.rs`, `apps/agent-engine/src/turn_review/capture.rs`, `apps/agent-engine/src/turn_review/git.rs`
- Modify: `apps/agent-engine/src/main.rs`

- [x] Resolve the actual worktree, Git directory, object directory and index through Git. Handle nested working directories, linked worktrees and unborn branches. Skip non-Git chats.
- [x] Use a private temporary index and object directory with read access to existing objects. Isolate Git environment overrides, hooks, external diff drivers and filters with side effects. Prevent writes to checkout metadata or the user’s object database. Decline unsafe configurations explicitly.
- [x] Inventory tracked and nonignored untracked paths on both sides. Include staged and unstaged worktree content, deletions and new files. Preserve unusual paths with NUL-delimited input. Avoid following symlinks or traversing submodules.
- [x] Bound file size, path count, total temporary bytes, worker concurrency and elapsed time. Detect oversized changes without reading unlimited bodies. Terminate and reap timed-out subprocesses. Remove owned temporary data on cancellation, failure and restart.
- [x] Build the sidecar. Record provisional limits for live calibration in Task 9.

### Task 3: Save full-context patches and enforce retention

**Files:**
- Create: `apps/agent-engine/src/turn_review/diff.rs`, `apps/agent-engine/src/store/turn_review/payload.rs`
- Modify: `apps/agent-engine/src/store/turn_review.rs`, `apps/agent-engine/Cargo.toml`, `apps/agent-engine/Cargo.lock`

- [x] Compare the two trees with Git. Produce status, old and new paths, counts and a full-context unified patch per eligible text file. Preserve final newline semantics and handle additions, removals, renames and mode-only changes.
- [x] Show metadata and a reason for binary or oversized files. Avoid false deletions if a path crosses the size limit. Treat a failed comparison as unavailable.
- [x] Compress each patch independently with a versioned codec. Validate lengths before decoding. Choose bounded payload storage outside ordinary journal events. Keep large compression and I/O off the service loop.
- [x] Publish metadata and payloads consistently. Recover abandoned writes. Enforce both retention limits on publication and startup. Keep newer small results safe if a single turn exceeds the budget. Reclaim unreferenced data during activity and at rest.
- [x] Build the engine with its standalone lockfile. Inspect saved sizes and cleanup during Task 9.

### Task 4: Connect capture to local turn boundaries

**Files:**
- Create: `apps/agent-engine/src/service/turn_review.rs`
- Modify: `apps/agent-engine/src/service.rs`, `apps/agent-engine/src/service/turn.rs`, `apps/agent-engine/src/service/queue.rs`, `apps/agent-engine/src/driver.rs`

- [x] Model capture as explicit states for starting, running, finishing and released work. Route worker completions, cancellation and deadlines through transitions. Keep the manager responsive to other sessions.
- [x] Start after worktree setup and immediately before dispatch. Gate the actual harness send on capture completion or deadline. Cover initial runs, reused harnesses, replacement runs and queued sends. Preserve prompt order and cancellation.
- [x] Keep steering and approval responses in the current turn. Inspect Codex’s late steer retry and async answers that start new turns. If the engine cannot observe a reliable baseline, mark that turn unavailable.
- [x] Finish after completion, error or confirmed interruption. Acquire the end tree before another queued turn can edit the same checkout. Let compression finish asynchronously. Flag overlapping independent chats on both records.
- [ ] Allow chat to continue after any capture failure. On restart, mark interrupted captures unavailable. Never reconstruct a missing boundary from the current checkout. Build and inspect live dispatch, steering and stop.

### Task 5: Deliver scoped summaries and historical documents

**Files:**
- Modify: `apps/desktop/src/session/events/incoming.rs`
- Modify: `apps/agent-engine/src/bridge.rs`
- Create: `apps/agent-engine/src/service/turn_review/commands.rs`, `apps/desktop/src/session/agents/turn_review.rs`, `apps/desktop/src/surfaces/review/turns.rs`
- Modify: `apps/agent-engine/src/service.rs`, `apps/desktop/src/session/agents/mod.rs`, `apps/desktop/src/session/agents/connection.rs`, `apps/desktop/src/surfaces/review/mod.rs`

- [x] ➕ Ignore a server lookup miss for a local journal owned by the agent engine. The isolated desktop previously closed its chat tab on opening. It stayed open after the guard.
- [x] Add local operations to list recent turns, open a comparison, read bounded chunks, release it and set project capture policy. Authorize from the owned session. Accept opaque keys instead of client-supplied filesystem paths.
- [x] Read bounded patches in a bridge worker. Ordinary command replies persist in SQLite. Bypass that queue for patch reads and release connection-owned handles on EOF. Keep patches out of the journal, logs and timeline.
- [ ] Send compact updates for completion, expiry and project generation changes to every bridge. Reload summaries on reconnect. Verify clearing with two windows open.
- [x] Use desktop StateSlots for selection, request lifecycle and bounded document ownership. Preserve the selected turn across incoming answers. Cancel abandoned reads and release retained data on close, disconnect or owner change.
- [x] Keep already-open content readable after normal eviction. Clear must invalidate all affected views and pending reads across windows, including temporary copies. Recheck the project generation before publishing.
- [x] Build both targets. Inspect a restart and rapid switches between two chats with different turns.

### Task 6: Add the Chat turns picker and pinned Review document

**Files:**
- Create: `plugins/review/turns.js`, `apps/desktop/src/plugin_host/native/diff/turns.rs`
- Modify: `plugins/review/init.js`, `plugins/review/panel.js`, `apps/desktop/src/plugin_host/native/diff.rs`, `apps/desktop/src/plugin_host/native/custom_diff.rs`
- Modify: `crates/opencode-plugin-spec/contract.json`, `plugins/opencode.d.ts`, `crates/opencode-plugin-spec/docs/api.md`, `crates/opencode-i18n/locales/rune/en.json` and corresponding Rune locales

- [x] Expose narrow, session-scoped document methods through the plugin contract. Regenerate affected bindings and docs. Keep native state and reads outside the JS VM. Offer no new remote or third-party access to private history.
- [x] Adapt the existing custom diff document flow for historical comparisons. Key documents, cached pages, viewed marks and selection by owner, session and turn. Preserve the existing server Turn path and its cache.
- [x] Make Git changes the default picker entry. List this chat’s recent turns newest first with prompt previews and totals. Include the latest empty turn and distinguish unavailable, expired and omitted content. Show a warning for known overlaps.
- [x] Reuse Single file, Continuous, split and unified views. Expand from saved context only. Preserve the selected branch base and live Files decorations. Hide historical comment, publish and restore actions.
- [x] Add the project capture setting to the local Review controls. Explain full-file context, limits and clearing. Keep re-enabling reachable while disabled. Require an explicit action to clear existing history. Disable and clear must stop pending writes.
- [x] Build desktop and inspect both entry states with the plugin loaded. Check locale coverage and the default Git comparison.
- [ ] Inspect a hosted request alongside the new picker.

### Task 7: Open the exact turn from the answer

**Files:**
- Modify: `apps/desktop/src/session/agents/timeline.rs`, `apps/desktop/src/session/agents/turn_review.rs`, `apps/desktop/src/shell/view/session/host.rs`
- Modify: `crates/session-view/src/lib.rs`, `crates/session-view/src/turn_diff.rs`, `crates/session-view/src/timeline/span.rs`

- [x] Map the originating journal event to its displayed answer during live delivery and replay. Respect the existing Changed files preference. Avoid duplicate tool-derived summaries.
- [x] Use a default-compatible host callback for a compact file count and line totals. Keep desktop routing out of session-view. Invalidate only the affected displayed turn when its summary arrives.
- [x] Open the same pinned selection as the picker. Prevent an ordinary panel-open reset from switching it back to Branch. Display expiry instead of silently opening another comparison.
- [x] Build desktop and compile the session-view examples. Inspect old and latest answers while another turn finishes. Check that empty answers receive no changed-files button.

### Task 8: Attach historical selections to drafts

**Files:**
- Create: `apps/desktop/src/session/composer/review_attachment/turn.rs`
- Modify: `apps/desktop/src/session/composer/review_attachment.rs`, `apps/desktop/src/session/agents/attachments.rs`, `apps/desktop/src/plugin_host/native/diff/turns.rs`, `plugins/review/turns.js`

- [x] Resolve the selected side and line range against the pinned file. Capture the literal excerpt, original path, side, line numbers and turn identity at selection time.
- [x] Use the existing draft attachment flow. Keep the excerpt stable on edits, navigation, queueing and ordinary expiry. Never fall back to current file contents or create persistent comments.
- [x] Disable selection for unavailable bodies. Respect attachment size limits and keep user-attached draft text separate from the history cache.
- [x] Build both targets. Inspect old-side deletions and new-side additions in draft previews and queued prompts.

### Task 9: Verify acceptance criteria

**Files:**
- Modify: `docs/plans/2026-12-19-turn-review.md` (execution checkpoint and observations)
- Adjust if measurements require it: `apps/agent-engine/src/turn_review/capture.rs`, `apps/agent-engine/src/turn_review/diff.rs`
- Modify: `apps/desktop/src/plugin_host/ui/dep_stamps.rs`, `apps/desktop/src/shell/perf/breakdown/mod.rs` for the allocation-tracking build.

- [x] Build the locked engine and desktop. Run `scripts/guardrails.sh`, `scripts/clippy.sh`, `cargo check -p session-view --examples` and `pwsh scripts/web.ps1 -Check` where available. Record unrelated failures separately.
- [ ] In live Codex and Claude Code chats, inspect pre-existing staged, unstaged and untracked edits. Include shell edits, new files, ignored files, deletions, binary and oversized content. Compare Git refs, stash, index and branch before and after a no-edit turn.
- [ ] Inspect a queued follow-up, steering, a stop after edits, failed capture, an empty turn and overlapping chats. Check linked worktrees separately. Confirm both entry points pin the intended turn across later edits and preserve the Git base.
- [ ] Check selection on both sides, copy, expanded gaps, missing data, restart, rewind, expiry while open and clearing during capture. Inspect oldest-first expiry under each limit in isolated app data. Verify disabled projects stay disabled after restart.
- [ ] Measure prompt delay, temporary disk usage and peak private memory on a clean and a busy checkout. Choose and record timeout, file and decoded-byte limits. Verify no persistent scratch objects or repository refs remain.
- [ ] Check retained byte accounting, memory breakdown, hot struct locks, dormant plugin behavior and rapid Alt+Down switches. Review upstream host diffs for wiring only. Record platform gaps and the final measured limits.

### Task 10: [Final] Update documentation

**Files:**
- Modify: `README.md`, `apps/agent-engine/README.md`, `docs/plans/2026-12-19-turn-review.md`

- [x] Explain the picker, answer summary, pinned selection and attaching a saved excerpt. Describe how to return to Git changes.
- [x] Document automatic capture, the project switch, full-file privacy implications, clearing, exclusions, overlap warnings and retention. Distinguish the saved payload budget from temporary storage.
- [x] Record the measured limits, completed checks and remaining gaps. Keep the design link valid if the plan moves.

## Post-Completion

### Global capture switch

The follow-up adds **Settings → Experimental → Capture chat turn changes** on local desktop. The engine saves the switch separately from project preferences. Turning it off cancels pending captures and skips new worktree scans for turn capture. Saved turns stay readable.

In an isolated profile, Settings search found the switch. Off persisted through restart. A Codex file creation produced no saved turn while capture was off. Re-enabling recorded the next edit. The saved patch remained readable while capture was off, and a disabled project stayed disabled after a global off/on cycle.

### Observations from the isolated macOS walkthrough

- The final desktop opened the saved comparison directly from an answer while Review was closed. A second bridge cleared the project using a moved worktree's saved identity. The desktop returned to Git changes. The engine retained all 326 journal events and no saved diff rows.
- The file filter survived switching to Continuous. Existing profiles with a saved `showTurnDiffs=false` needed Changed files enabled manually. New local chats use the local default when that key is absent.
- Scope corrections during review covered project identity, stale responses, rewinds, capture deadlines, PR/MR navigation, keyboard ownership, optional plugin methods, historical document types, filter retention and documentation. Direct quote attachment uses the existing queue format.
- A first discovery failure without a known project can leave no turn record. Oversized files use metadata and bounded content samples. A middle-only change with identical size and modification time may escape detection.

- The locked engine and desktop built. Desktop used dev-fast with knobs and stories. Without stories, the existing activity story imports unavailable definitions.
- Guardrails passed 14/14 with 93 effective App fields. Session-view examples and the allocation-tracking build passed. PowerShell was unavailable. The rustup WebAssembly check and Bun web clock check passed separately. Clippy passed 2/9 configurations.
- Codex changed one line in a checkout with unrelated staged, unstaged and untracked edits. The patch took 116 compressed bytes. The next explanation had no changes. The index, branch, stash and refs stayed intact.
- Overlapping chats marked the same edit. Stopping a linked-worktree turn preserved a rename. Binary and 3 MiB files showed omission notices. The ignored file stayed out of the list.
- The desktop showed a pinned turn through a later edit. The picker and timeline opened historical text. A queued prompt preserved both sides as separate quotes. Codex returned the two quoted words in order.
- Two bridge connections observed project clear. A stale read failed and disabling persisted on restart. The desktop used 145 MB of physical memory during a small comparison. One clean linked checkout used 24 KiB of scratch space while active. The completed captures left no scratch objects.
- The 3 s capture deadline, 2 MiB file limit, 9 MiB patch limit and 16 MiB decoded document limit remain provisional. The small walkthrough cannot establish large-checkout performance.
- Claude Code reported no active sign-in. Automatic approval review blocked a rewind check. Offscreen inspector input sometimes produced a blank transcript until a native redraw. The rapid-switch latency remains unverified.

Record outstanding platform or provider checks when a local CLI, signed-in account, Windows host or web toolchain is unavailable. No provider API changes, file restore workflow or remote history migration are part of this release.
