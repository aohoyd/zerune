# Keep Review stable across tab switches

> **Execution:** use `/planning:execute` to implement this plan task-by-task with fresh subagents.

**Goal:** Return to an open review on the same line or comment, with the file tree and diff visible on the first frame.

**Architecture:** Keep the last complete view with its owner while the user is away. Reuse existing native documents and plugin data within a shared limit for inactive reviews. Refresh in the background and preserve the reader’s position when rows change.

**Tech Stack:** Zerune desktop, Rust, Rune, Psychoscript CommonJS plugins.

**Design:** none

**Base:** dev@ff9695187

## Overview

The user sees an empty Review for about half a second on some switches. When comments arrive, the content jumps. This affects more than one navigation path.

**Diagnosis verified for local Git.** The fixture reproduced scroll loss on panel and session switches. The live server exposed two more causes. Background reads dropped comment excerpts from unchanged diffs. A large diff could also lose both copies of its patch data on hide.

| Navigation | Expected result |
| --- | --- |
| Review → Files → Review | The same document resumes, including the tree, filter, folds and scroll position. |
| Session A → B → A | A resumes with its own diff, comments and selection. B never appears under A’s title. |
| PR Changes → Discussions → Changes | The viewport stays put unless the user chose a thread to reveal. |
| PR A → list → B → list → A | Reuse A only if its identity and revision match. Restore list navigation independently. |
| PR → chat → Back to PR | Honor the existing bookmark and pinned revision. Keep private PR drafts separate from chat. |
| First visit or eviction | Show the correct review header and loading state immediately. Restore the saved position when content arrives. |

## Context (from discovery)

- `apps/desktop/src/shell/memory_reclaim.rs` requests a cold trim when a visible panel disappears. Explicit close has a separate path. A trim request alone does not prove a document was released.
- `features/review/src/reclaim.rs` can release inactive payloads during maintenance. `engine/reads.rs` already refreshes loaded diffs in place. Local branch reads bypass the directory cache because bases can differ.
- `plugins/review/local_comments.js`, `forge_comments.js` and `branch_picker.js` reset state on route changes. A temporary absence of threads can alter file order and switch the viewer between single and continuous documents.
- `plugins/change-request/init.js` discards inactive session entries. `plugins/review/ext_requests.js` closes their previews. Keeping only one of these layers would still require reconstruction.
- `features/review/src/reading.rs` restores a visible code line or file after a rebuild. A comment can occupy the top of the viewport, and the line alone loses its vertical offset.
- The working tree includes ongoing [PR review work](2026-12-17-pull-request-review.md). Preserve its revision, handoff, paging, draft and publication rules. Recheck paths and ownership before editing.

## Development Approach

- **Testing approach** — Build and inspect the running app. AGENTS.md prohibits writing or running automated tests.
- Work through the tasks in order. Keep each change focused. Update this plan if observations change the scope.
- Start in the plugins. Keep native policy in Review-owned modules and limit upstream host changes to wiring. Preserve persisted keys and other embedders’ defaults.
- Keep switching synchronous. Only coalesce invisible background work during held repeats. Avoid full-panel refreshes on hover, persistent screenshots and timers that wake idle VMs.

## Testing Strategy

Use the same checkout, layout and navigation sequence before and after each change. Inspect a live session with no comments, one with a tall thread and one with comments above the viewport. Use an existing story or fixture for repeatable layouts. Live navigation is essential because offline and live cleanup policies differ.

## Progress Tracking

The main session checks off completed items immediately. Mark new work with ➕ and blockers with ⚠️. Update the checkpoint at task boundaries and on pause.

## Execution checkpoint

- Plan docs/plans/2026-12-18-review-tab-continuity.md, dev@ff9695187. Start and current HEAD ff9695187.
- Preserve the original 90 status entries, including unrelated changes and overlapping PR work in plugins, desktop, storage, Review, generated bindings and stories. Nothing staged at start.
- User approved subagent execution. No automated tests, commits or external writes. Use builds and live inspection.
- Follow-up verified with an isolated local OpenCode server and a disposable Git checkout. Keep changes in the checkout. The installed app remains unchanged.
- Tasks 1–8 implemented. Sweep phase 1 fixed 6 major and 3 minor issues. Phase 2 fixed 5 major issues and partially resolved 1 after the permitted retry. No critical findings. Dev-fast build, JS syntax, generated contract, Review wasm and session-view examples passed. The plan stays active for the remaining live and compile checks. Next investigate the separate tall-card expansion toggle and verify hosted switching on a live server.

## Solution Overview

Visibility controls rendering and foreground work. A hidden review can keep its document. When space runs out, keep a small bookmark and release the heavy data. On resume, display the matching document immediately. Replace visible rows only when the content changes.

## Technical Details

Use one explicit lifecycle for each retained view. Keep the existing provider state machines responsible for their own requests. Use a pure `step(state, event) -> effects` transition. Callers perform I/O, cancellation, disposal and redraws.

| State | Data and transitions |
| --- | --- |
| Released | Keep an optional bounded bookmark. Open starts Loading. Explicit close removes the in-memory entry. |
| Loading | Own the request ticket and restore target. A matching result becomes Visible. Hide cancels the read. Failure exposes the existing retry action. |
| Visible | Own the complete view. Refresh retains it through success or failure. Hide cancels foreground reads and moves the view to Suspended. |
| Suspended | Hold the view without polling. A matching return resumes it. Eviction saves the anchor and releases payloads. |

Scope ownership by server, displayed session or PR page, checkout and source. For local changes, include the selected base and checkout identity. For hosted reviews, include repository, request URL and exact base/head revisions. The shared `board` key cannot identify a PR. Keep content versions separate from ownership so edits can refresh in place. Reject late completions by owner and request generation. Never reuse live callbacks from a disposed VM.

Use the existing inactive allowance of 16 MiB native and 2 MiB web as the proposed combined ceiling for suspended Review data. Preserve stricter plugin and document limits. Count shared buffers once and include retained JS data, native projections and attached text. Evict least recently displayed inactive views first. Keep visible views pinned. Bound lightweight bookmarks independently. If a view exceeds the allowance, retain only its bookmark. Keep the existing sidebar tab open.

## What Goes Where

The plugins own request data and thread selection. The Review feature owns local documents, retention policy and reading position. The desktop host connects visibility, custom documents and memory accounting. The main session handles live inspection.

## Implementation Steps

### Task 1: Identify the first frame that loses content

**Files:**
- Inspect `apps/desktop/src/shell/memory_reclaim.rs`, `apps/desktop/src/plugin_host/native/diff/state.rs` and `features/review/src/engine/reads.rs`.
- Inspect `plugins/review/panel.js`, `plugins/review/continuous.js` and `plugins/change-request/detail.js`.
- Record findings in this plan.

- [x] Record the working tree and build the dev-fast profile. Launch with `--plugin-hot` and an isolated fixture instead of the script’s live server.
- [ ] Repeat each navigation path above, both immediately and after idle cleanup. Record the visible file, thread, scroll offset and first frame on return.
- [ ] Follow the document ID, payload scope, tree version, comment readiness and native projection through each switch. Use existing traces where available. Keep private identifiers out of the plan.
- [x] Trace the release paths. Cleanup can drop inactive hunks, and a newer summary can replace a full document. Session changes also reset discussion data. No single unconditional local clear explains every switch.
- [x] Read the official desktop panel and refresh model in `463cd7d39`. The upstream panel shows loading only without rows and refreshes loaded diffs in place. Preserve this behavior.

Baseline observations in the running dev-fast fixture, Continuous mode without comments

- At 629 pt wide, Changes → Session → Changes moved line 14 of the first file from y=126 to y=477 after a 351 pt scroll.
- At 1268 pt wide, Review → Open file → Review replaced `stream.ts` at the viewport top with the first file. Alt+Down then Alt+Up moved line 20 of the first file from y=325.5 to y=677.5 after a 352 pt scroll.
- Narrow process footprint was 142,673,168 bytes. The offline fixture did not reproduce the live half-second blank state.
- After Task 3, Alt+Up and Alt+Down restored independent filters (`stream` and `store`) and the correct local thread. A partially visible card moved from y=93.72 to y=281.77 on return. The viewport still needs Task 5.
- The first Task 5 implementation held a partial card at y=106, with line 20 at y=703.5 through both switches. The narrow third-file case still drifted by 66 pt. The row marker then kept line 20 at y=398 while the row stack grew from 3042 to 3108 pt. The first file stayed at y=126.

### Task 2: Preserve local diffs when Review loses visibility

**Files:**
- Create `features/review/src/retention.rs` for the policy.
- Modify `features/review/src/lib.rs`, `features/review/src/reclaim.rs` and `features/review/src/engine/reads.rs`.
- Wire through `apps/desktop/src/shell/memory_reclaim/trim.rs` and `apps/desktop/src/plugin_host/native/diff/state.rs` as needed.

- [x] Map hide, resume, explicit close, owner change and memory pressure to distinct events. Preserve the active path, tree, folds, filter and native document together.
- [x] Apply the same retention decision during active and idle cleanup. Keep the existing four-session cap. Drop heavy buffers off the UI thread.
- [x] Resume a matching full document before scheduling reads. Prevent a late summary from replacing it. Keep the existing local branch cache isolation.
- [x] Refresh dirty content in place. Preserve the current document on failure and use existing retry controls. Skip a rebuild when the result is unchanged.
- [x] Inspect Review ↔ Files and A ↔ B without comments. The tree and hunks appeared together in the fixture. The viewport still returned to the top. Task 5 must restore the scroll container on remount even when the data survives.

### Task 3: Keep comments and file order together

**Files:**
- Modify `plugins/review/local_comments.js`, `plugins/review/forge_comments.js`, `plugins/review/branch_picker.js` and `plugins/review/continuous.js`.
- Include `plugins/review/init.js` and `plugins/review/panel.js` for per-owner filters and cache cleanup. Inspect `plugins/change-request/overlay.js`.

- [x] Restore each session’s filter before rendering. Keep the last complete thread data and selected thread. Rebind actions to the current owner on resume.
- [x] Distinguish pending discussions from a successful empty result. Preserve comment-only files, general comments, counts and the reading mode during refresh.
- [x] Reconcile local drafts and remote receipts by stable ID. Apply file order, annotations and ranges together. Keep the existing base visible during checkout discovery.
- [x] Revalidate the destination before any reply, attachment or publication. Ignore stale completions after a route or source change.
- [ ] Inspect single-file, continuous and comments-only modes. Confirm a delayed response cannot briefly clear the tree or hide the selected comment.

### Task 4: Resume hosted reviews without crossing revisions

**Files:**
- Modify `plugins/change-request/init.js`, `plugins/change-request/detail.js`, `plugins/review/ext_requests.js` and `plugins/review/request_document.js`.
- Include `plugins/review/request_threads.js`, `plugins/review/ext_comments.js` and `plugins/change-request/snapshot.js`. Inspect `apps/desktop/src/plugin_host/native/custom_diff/request.rs`.

- [x] Separate leaving a page from closing its review. Keep the last successful discussions for the same revision through retry and failure in Changes and Discussions. Cancel hidden reads and detach handlers.
- [x] Restore the matching group, query, Viewed marks, selected thread and bookmark before rendering. Keep the current group size and byte limits.
- [x] Check the requested revision before reuse. Keep pinned reviews on their saved revision until Update. For a different PR, show only that PR’s data or its loading state.
- [x] Preserve the existing draft and submission lifecycles. Never replay a write on resume. Release resources on explicit close, server change and disposal.
- [ ] Inspect PR A → B → A, section changes and chat handoff. Confirm the correct list position, revision and private draft ownership without publishing.

### Task 5: Keep the same line or card at the same height

**Files:**
- Modify `features/review/src/reading.rs` and `apps/desktop/src/plugin_host/native/diff/continuous.rs`.
- Inspect `crates/opencode-code-view/src/diff/state.rs` and `apps/desktop/src/plugin_host/native/custom_diff/annotations/discussion.rs` for row geometry.

- [x] Preserve the scroll container offset across unmount and remount of an unchanged view. For a rebuild, capture the current anchor immediately before replacement.
- [x] Save the file path, stable thread ID or side and line, and signed offset from the viewport top. Cover partially visible cards and folded file headers.
- [x] Resolve the anchor after layout and apply its offset before the replacement becomes visible. If the row disappeared, prefer the nearest surviving line, then its file header, then the next surviving file.
- [x] Coordinate `plugins/review/request_threads.js` with native restoration. Consume each explicit reveal once. Cancel deferred scroll on input, hide and owner change.
- [ ] Inspect a tall card and a partially visible code row while comments arrive above them. Check resizing, thread removal and the last file disappearing.

### Task 6: Enforce memory limits across local and hosted reviews

**Files:**
- Modify `features/review/src/retention.rs`, `apps/desktop/src/plugin_host/native/custom_diff.rs` and `apps/desktop/src/shell/perf/breakdown/caches.rs`.
- Inspect `apps/desktop/src/plugin_host/runtime/dormant_sweep/mod.rs` and `plugins/review/panel.js`.

- [x] Reserve bounded shares for each VM and native store before retaining data. Protect visible documents during custom diff admission. Invalidate stale handles on disposal.
- [x] Enforce the budget on suspension, growth and sweeps. Evict related payloads together and clear stale handles. Preserve dormant VM behavior.
- [x] Expose retained bytes and eviction reasons in the existing performance breakdown. Avoid duplicate charges for shared documents. Check 64-bit size locks and file limits.
- [ ] Inspect large reviews under pressure and after rest. Confirm eviction restores a bookmark and never exposes another review’s rows.

### Task 7: Verify acceptance criteria

**Files:**
- Record observations and outstanding limits in this plan.

- [x] Repeat the original reproductions from Task 1 in the live app. Record any path that remains unverified.
- [ ] Confirm unchanged warm returns have no empty frame, placeholder, file-by-file refill, repeated reveal or visible shift. Check the same anchor at the same vertical offset.
- [ ] Exercise rapid Alt+Down taps and held repeats. Confirm 0 ms switch delay, cancellation of abandoned reads and no stuck spinners.
- [ ] Inspect distinct A/B filters, changed files, delayed or failed discussion reads, explicit close, VM disposal, eviction and server changes. Check narrow and wide layouts.
- [ ] Compare OS private memory, heapLive and memory.breakdown during activity and at rest. Check the 200 MB active and approximately 100 MB idle targets.
- [x] Run available guardrails, Clippy and compile checks. Record unavailable tooling or pre-existing failures separately.

Verification notes

- The combined dev-fast build preserved line 20 at y=398 in narrow Changes. In wide Continuous, a partially visible local comment stayed at y=106 with line 20 at y=703.5 through Open file and repeated Alt+Down/Alt+Up. The inspector showed the tree and hunks together. Comments-only and explicit close/reopen retained the correct local thread. No exact timing measurement.
- With Review hidden, the trace reported 72,727 suspended bytes, 88,605 total Review bytes and 27,636,917 live heap bytes. The monitored process peaked at 553,223,464 bytes and later sampled 184,976,680. A separate narrow process used 113,001,720 after rest. These figures do not establish the memory targets. Rune also warned that the overview track differed during region reuse.
- Guardrails passed 12/14. Existing failures were the agent engine codex file family and PR story registration. App fields 93/94. All 69 generated bindings matched. Full Clippy passed 2/9 groups. Targeted Clippy reported diagnostics on unchanged lines. JS syntax, session-view examples and the Review wasm build passed. PowerShell and Bun unavailable. Direct web compilation hit existing native-only code in session/menu.rs:196.
- Still open: PR/forge navigation, previews exceeding the retention limit after sharing, discussion failure, deleted anchors, exact switch timing and memory targets.

Local Git follow-up

- The release binary matched the installed app. With one local comment, the first frame restored y=93.33. Two unchanged Git reads followed and the card moved to y=210. Each read replaced the document with a version missing its comment excerpt and then put it back.
- Keep verified excerpts with each review through revalidation. Preserve unaffected excerpts when another patch changes. Use the row position when the annotation layout is unchanged.
- In the 123-file checkout, the original and projected diffs together used an estimated 10,435,227 bytes. Hiding Review evicted both under the 8 MiB limit. Share the patch when the original hunks cover the comments and file order matches.
- On the final dev-fast build, the local card stayed at y=93.31 through Review → Open file → Review, the background reads, a real edit in another file and a session round trip. In a separate session without comments, line 240 moved from y=636.33 to y=636.32. Also inspected single-file and comments-only returns. First opens and evicted data still require a read.
- Desktop and Review wasm compilation passed. The same two guardrails failed and Review Clippy reported 17 existing diagnostics. Stopped the temporary server and isolated windows.

Final sweep and live inspection

- Phase 1 corrected mounted document protection, eviction order, provider preparation, tall-row tracking, hosted reply expansion and ready context restoration. The smaller fixes covered checkout retries and two documentation issues.
- Phase 2 corrected interrupted Show all reads, hosted context completion on hidden previews, hidden refresh accounting, eviction bookmarks and the documented cancellation rules. The plugin contract now includes `SuspendReview()` and `EvictedReview()`. All 69 generated files matched.
- The final build kept the line at y=398 despite a 66 pt remeasurement. A 1,119.5 pt local card stayed at y=-34 through narrow Changes → Session → Changes. Wide Review → Open file → Review and Alt+Down → Alt+Up preserved y=-106 and the line below at y=1505.5.
- ⚠️ The remaining anchor issue involves a projection change. Scroll into a tall first-line draft in Continuous. Toggle Show all lines and Hide non-diff lines repeatedly. The first corrected expansion kept y=-142. Collapse moved the card to y=-106. After scrolling down and back, another expansion reset it to y=210. Ordinary line 20 stayed at y=325.5 on both toggles. Keep this check open.
- All fixture processes stopped. No remote review was submitted. No automated tests were written or run.

### Task 8: [Final] Update documentation

**Files:**
- Modify `docs/memory-and-performance.md` and this plan.

- [x] Document retention limits, eviction order, ownership boundaries and the behavior after eviction.
- [x] Review upstream host diffs for wiring only. Record live results, unresolved issues and any deviations from this plan.

## Post-Completion

If a live GitHub or GitLab account is unavailable, record which provider paths still need inspection. No review submission, remote changes or deployment are required.
