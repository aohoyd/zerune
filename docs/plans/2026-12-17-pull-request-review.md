# Full-page pull request review

> **Execution:** use `/planning:execute` to implement this plan task-by-task with fresh subagents if the user selects that workflow.

**Goal:** Open a GitHub PR or GitLab MR without a chat, review the published diff with chat’s Review UI, and submit a review from the request page.

**Architecture:** The change-request plugin owns navigation, snapshots, drafts and publication. Review renders the same comparison in the page and in chat. The desktop host mounts Review in the page and routes explicit chat handoffs.

**Tech Stack:** Psychoscript CommonJS plugins, Rust, Rune, opencode-code-view, gh and glab.

**Design:** [docs/plans/2026-12-17-pull-request-review-design.md](2026-12-17-pull-request-review-design.md)

**Base:** dev@ff9695187

## Overview

**Reproduced on desktop.** The original row handler opened `review:changes` in the side pane. The panel owner was `board`, but `prepare_side_frame` in `features/panels/src/view/region/frame.rs` required an active chat. The inspector showed a zero-width side region after the click. The same request now opens inside the page without a chat.

The first milestone is a visible request with a working Back action on both wide and narrow windows. Subsequent tasks bring the snapshot up to chat Review parity, add private drafts and provider actions, and connect an ordinary chat. Opening a request never checks out a branch. Merging and worktree creation are outside this design.

## Context (from discovery)

- `plugins/change-request/board.js` owns the list, project picker, search and pagination. `board_state.js` manages page fetches. Keep the list alive as data while showing detail.
- `apps/desktop/src/plugin_host/ui/slots/request_page.rs` already hosts the page and has a narrow-only path to Review. The window-scoped `change-request.review` contract connects the two plugins.
- `plugins/review/ext_requests.js` constructs an empty inventory document and parses one file at a time. `continuous.js` forces requests to single-file mode. `ext_comments.js` has a separate drawer and suppresses editing for the board.
- `plugins/review/discussion_cards.js` and the local thread model provide the shared UI. `plugins/change-request/post.js` already handles provider-specific locations. Keep the current branch overlay and session-owned chat findings working.
- The native custom document store caps each plugin at 64 documents and 16 MiB retained. Continuous reading currently uses session data. Enabling the toolbar alone cannot give a custom snapshot the same behavior.

## Development Approach

- **Verification approach:** Build and inspect the running app. AGENTS.md prohibits writing, fixing or running tests. This applies to every task, including delegated work.
- Complete each task and its inspection before continuing. Record any unavailable verification and the reason. Update this plan when scope changes.
- Read the official OpenCode source for each affected behavior before editing. Cite the applicable source in code. Keep fork policy in feature-owned modules. Limit upstream host changes to wiring.
- Preserve contract keys, persisted values, session ownership and existing shortcuts. Localize new controls through the owning plugin. Use existing dialog presets and arrow cursors. Keep Rust files within 800 lines.

## Testing Strategy

Use `scripts/dev-fast.sh --plugin-hot` for desktop iteration. Rebuild after Rust or contract changes. Use live local projects with authenticated read access or existing stories and fixtures. Inspect actual UI behavior without assertions. Stop before any external write, including posting a reply, approving a request or contacting an agent. Record unobserved write outcomes separately.

## Progress Tracking

The main session marks completed steps immediately and updates the checkpoint at task boundaries and on pause. Prefix new tasks with ➕ and blockers with ⚠️. Keep one current checkpoint.

## Execution checkpoint

- Plan `docs/plans/2026-12-17-pull-request-review.md`, base `dev@ff9695187`, execution start `ff9695187`, current HEAD `ff9695187`.
- Scope — initial untracked design and plan only. Preserve unrelated edits. No commits.
- Decisions — approved full page, shared Review, private drafts, explicit updates, opt-in chat context. No tests or external writes.
- Tasks 1–8 and 10 implemented. Task 9 partial. Exclude concurrent story prototype and zerune-prototype skill files.
- Phase 1 fixed 2 critical, 6 major and 5 minor findings. Phase 2 fixed 4 major findings. No dismissals or outstanding sweep findings.
- Dev-fast desktop build, session-view examples, pinned wasm compilation, web clock via Node shim, generated contract and diff check passed. Guardrails passed 12/14. Existing agent-engine codex_* layout and unrelated prototype registration failed. Clippy reported existing errors. Remaining configurations incomplete.
- Keep this plan active. Next compare memory against the baseline and complete outstanding read-only verification.
- Manual checks — Reproduced zero-width PR region before edits. Opened the same PR after edits. Confirmed file navigation on one 29-file document, Viewed across modes, expansion, split/unified, filter and list return, rapid selection, missing login notice and 390/540 pt controls.
- GitHub walkthrough confirmed status refresh, current thread jump to line 403, outdated line 363, private draft after restart, reply draft, both preview cancellations and chat return. An unchecked draft stayed out of the unsent composer. Opt-in added it. Returned to the same line and page 2 row. No checkout changes. Closed the isolated app and service and removed the disposable profile.
- Dev-fast physical footprint was 170.5 MiB with PR open, 181.8 idle and 426.1 peak. No comparable baseline. Inspect eviction, Alt+Down, theme/server changes, unavailable files, multiple document groups, account switches, simultaneous edits, revision swaps, retries and draft relocation.
- GitLab, external submissions, uncertain receipt recovery and promotion after sending remain unverified. A crash before dispatch can leave an uncertain claim locked.

## Solution Overview

Use the full page at every width. The request page keeps the PR header, Overview, Changes and Discussions. Mount Review only in the Changes body. This removes the dependency on a chat side pane and gives the diff the entire available width. Keep ordinary session panel rules intact.

The same Review code consumes local Git and published comparisons. Each source supplies files, hunks, context, navigation and permitted actions. The published source reads the pinned revisions. A selection in Discussions focuses a thread in that same document.

## Technical Details

- Identify private work by server, provider host, signed-in account, canonical repository and request number. Add base and head object IDs for a snapshot. Keep the display owner separate from that identity. Never persist credentials. A different account must not inherit drafts.
- Use explicit states with a single `step(state, event) → effects` per lifecycle. Use tagged variants in JS and enums in Rust. Callers perform I/O, focus and redraw. Treat async results as events keyed to the initiating owner, revision and operation. Cancel abandoned foreground reads and discard stale completions.
- Keep list search, filter, cursor and scroll separate from the detail bookmark. The latter holds the tab, file, scroll anchor and thread. Share display preferences with chat. Isolate reading progress across unrelated comparisons.
- Preserve both old and new paths, side, line range, excerpt, remote thread ID and source revision where applicable. A reply targets a thread. A general comment has no line anchor.
- Keep bounded in-memory documents and source windows. Release handles on close, eviction or plugin disposal. Keep durable user drafts outside evictable caches. Never restore an unavailable pinned revision by silently loading the latest one.

## What Goes Where

Implementation Steps cover work in this repository. Post-Completion records verification that would require external writes or provider access beyond the local environment.

## Implementation Steps

### Task 1: Open a selected request in the page

**Files:**
- Modify: `plugins/change-request/board.js`, `plugins/change-request/init.js`, `plugins/review/init.js`, `plugins/review/ext_requests.js`
- Modify: `apps/desktop/src/plugin_host/ui/slots/request_page.rs`
- Create: `plugins/change-request/detail.js`

- [x] Before edits, open a local project with a known request. Click a row from Home and from a session. Observe selection, provider load, panel resolution and visible content. Compare wide and narrow windows. Record the first failure.
- [x] Trace the existing narrow panel renderer and plugin slot lifecycle. Use existing panel rendering and registration where possible. Give the page an explicit detail owner, dimensions, invalidation and close callback. Keep `active_session_id()` unchanged.
- [x] Drive list, opening, detail and failure through page transitions. Mount the selected request immediately with its title and loading state. Use the existing snapshot preview for this milestone. Replace the board’s side-pane open and mobile-only Back path with one page-owned transition. Open Changes by default.
- [x] Show actionable load, authentication and disabled-plugin errors. Retry the same selection. Back releases the detail and restores the loaded list, project, search, filter and scroll. Ignore late replies after Back or a project change.
- [ ] Inspect a successful open, provider failure, retry and Back at both widths. Confirm an existing chat panel keeps its state and the checkout is unchanged.

### Task 2: Load the pinned multi-file comparison

**Files:**
- Modify: `plugins/change-request/provider.js`, `plugins/change-request/init.js`, `plugins/review/ext_requests.js`
- Create: `plugins/change-request/snapshot.js`
- Modify as needed: `apps/desktop/src/plugin_host/native/custom_diff/create.rs`, `apps/desktop/src/plugin_host/native/custom_diff/document.rs`

- [x] Capture metadata, patch and revision identity together. Reject a mixed revision if the request moves during loading. Start discussion reads separately so slow or unavailable threads do not block the diff.
- [x] Pass the ordered multi-file patch to the native document constructor once per loaded comparison. Verify its multi-file parsing, paths, tree and focus behavior. Extend the constructor only where those capabilities are missing. Use one document up to 64 files, 2 MiB per call and 10,000 lines per file. Above these limits, retain full navigation and load bounded groups. Flag an oversized single file.
- [x] Replace the empty tree and per-file preview pair. Preserve file counts and explicit unavailable states for binary, rename-only, truncated and oversized changes. Use bounded windows for large comparisons. Never present an incomplete diff as complete.
- [x] Keep immutable data separate from each view’s selection and scroll. Bound and release documents, including on server switch. Support a pinned read by object ID or report that the requested revision is unavailable.
- [ ] Inspect multiple files, a rename and a file without text hunks. Change selections rapidly and confirm the title, paths and rendered revision stay together.

### Task 3: Share the chat Review surface

**Files:**
- Modify: `plugins/review/panel.js`, `plugins/review/continuous.js`, `plugins/review/ext_requests.js`, `plugins/review/workflow.js`
- Modify: `apps/desktop/src/plugin_host/native/custom_diff/render.rs`, `apps/desktop/src/plugin_host/native/diff/continuous.rs`, `apps/desktop/src/plugin_host/native/diff/viewed.rs`
- Create: `plugins/review/request_document.js`

- [x] Adapt the snapshot to Review’s existing file order, active path, focus, filter and reading controls. Remove the request-only single-file restriction once the native path can draw the full document.
- [x] Factor session-dependent reads out of the continuous viewport. Feed it snapshot data and the correct view owner. Reuse the same toolbar, folding headers, Viewed controls, overview rail and file sidebar as chat.
- [x] Resolve expanded context against the published old and new files. On GitHub, distinguish the diff merge base from the target tip. If context is unavailable, keep the hunks visible and explain the limitation.
- [x] Keep branch selection and local-file actions specific to applicable sources. Preserve local Git and chat PR behavior at narrow widths. Omit the mock’s duplicate toolbar and progress bar.
- [ ] Inspect identical PRs in chat and on the page. Compare single and continuous reading, split and unified modes, filtering, expansion, Viewed, keyboard navigation and sidebar collapse.

### Task 4: Connect Overview and Discussions to the same request

**Files:**
- Modify: `plugins/change-request/detail.js`, `plugins/change-request/provider.js`, `plugins/change-request/discussions.js`, `plugins/change-request/locales/en.json`
- Modify: `plugins/review/ext_comments.js`, `plugins/review/discussion_cards.js`, `plugins/review/local_comments.js`, `plugins/review/locales/en.json`
- Create: `plugins/review/request_threads.js`

- [x] Render the title, author, branches, state and provider link in the page header. Include the description, available checks and review status in Overview. Route external links through the existing host policy.
- [x] Give Discussions and Review the same records, IDs and counts. Keep general, outdated and unresolved threads readable. Show a discussion-specific retry when only that read fails.
- [x] Replace the snapshot drawer with shared cards, file badges, comments-only mode and previous/next thread navigation. Preserve chat’s local finding actions. Keep unpublished chat notes private to their sessions.
- [x] On thread selection, open Changes, reveal its file and side, expand available context and focus the card. Show the original location when a reliable match is missing.
- [ ] Inspect a general discussion, multiple comments on one line and an outdated thread. Confirm switching sections never drops the pinned comparison.

### Task 5: Save private PR comments and replies

**Files:**
- Modify: `plugins/change-request/plugin.toml`, `plugins/change-request/init.js`, `plugins/change-request/detail.js`, `plugins/review/request_threads.js`
- Create: `plugins/change-request/drafts.js`
- Extend the native comments service and its plugin bindings for acknowledged, cross-window storage. Follow `apps/desktop/src/plugin_host/services/comments/reviews/forge.rs`.

- [x] Add a durable request-scoped collection using the plugin store. Partition records by the private owner key above. Give each draft a stable ID and original revision. Keep existing session storage compatible. Require an acknowledged write to durable storage. Store.Value.Set alone can defer writes. Share a transactional claim across windows and reject conflicting updates.
- [x] Connect the shared gutter, range selection, general comment and Reply controls. Save privately by default. Support editing and discarding a draft. Surface save failures without losing typed text.
- [x] Show the pending count and review summary. Keep cards and Discussions synchronized. Retain drafts when closing the PR, reopening the app or switching to chat.
- [ ] Inspect drafts after a restart and after changing project or account. Confirm no request draft enters the chat composer or a provider automatically.

### Task 6: Detect and accept revision changes

**Files:**
- Modify: `plugins/change-request/snapshot.js`, `plugins/change-request/detail.js`, `plugins/change-request/drafts.js`, `plugins/change-request/post.js`, `plugins/review/request_document.js`

- [x] Check remote identity on refresh, return from chat and before publication. Keep the pinned comparison visible when a newer revision exists. Offer **Update**. Distinguish a failed check from an unchanged revision. Display an Update banner until the user accepts.
- [x] Load the replacement separately on Update. Swap only after a coherent read. A failed update must leave the previous diff, drafts and bookmark usable.
- [x] Carry Viewed forward only when both sides of the file comparison are unchanged. Restore the nearest valid file and thread. Re-anchor drafts only on a verified match. Preserve ambiguous excerpts for manual repositioning. Flag drafts that require relocation in the review preview and Discussions.
- [x] Invalidate any open submission preview when the target changes. Require the reviewer to open the newer revision before approving it.
- [ ] Inspect an already updated request with an older saved pin where available. Confirm that a missing revision, failed refresh or ambiguous match cannot silently move a draft.

### Task 7: Preview and publish a review

**Files:**
- Modify: `plugins/change-request/post.js`, `plugins/change-request/publish_comment.js`, `plugins/change-request/detail.js`, `plugins/change-request/drafts.js`, `plugins/change-request/locales/en.json`
- Create: `plugins/change-request/submit.js`, `plugins/change-request/github_review.js`, `plugins/change-request/gitlab_review.js`

- [x] Verify current GitHub and GitLab review operations, revision guards, available permissions and batching semantics against provider documentation. Gate unsupported actions by host, account, request state and role. Explain unavailable decisions.
- [x] Use one preview for **Post now** on a single item and **Review** on selected drafts plus a summary. Show destination, revision, exact text, location, recipients’ visibility and decision. Offer Comment, Approve and Request changes where supported.
- [x] Recheck account, revision, permissions and anchors before dispatch. Warn on changes and invalidate stale confirmation. Never silently convert a line comment to a general one. Require an explicit final action.
- [x] Model preview, submitting, partial success, uncertain outcome and completion explicitly. Use provider-native batches where possible. Track each comment, reply and decision separately when multiple calls are necessary. Do not send a separate approval after an earlier failure.
- [x] Save durable intent before dispatch and receipts on success. Reconcile uncertain outcomes with remote comments, threads or review decisions before retry. Keep unresolved items private and pending. Never blindly replay a write after a timeout or restart. Claim the operation across windows and await the storage acknowledgement. Block dispatch if this fails.
- [x] Inspect both preview paths and cancellation without sending. Check that closing the preview keeps all drafts. Record unverified provider behavior in the checkpoint.

### Task 8: Open a regular chat and return to the same place

**Files:**
- Modify: `plugins/change-request/init.js`, `plugins/change-request/detail.js`, `plugins/review/ext_requests.js`, `plugins/review/request_threads.js`
- Modify as needed: `apps/desktop/src/plugin_host/bridge/requests/dispatch.rs`, `apps/desktop/src/shell/nav/route.rs`
- Create: `plugins/change-request/handoff.js`

- [x] Save a return bookmark for the originating window and PR. Capture the selected lines or thread. Show an opt-in list of private drafts, initially empty. Take path, side and range from the custom document gutter and resolve text against the pin. Extend `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs` if needed.
- [x] Trace `Layout.NewDraft(directory, prompt, review)` through draft creation and promotion to a session. Bind the exact snapshot and open Review in the regular chat. Supply the selected context to the unsent composer. Keep private draft bodies out of the default prompt and snapshot.
- [x] Use the existing review context and session store to restore the pin. Do not depend on a request entry surviving VM disposal. If the pin cannot load, explain why and preserve the return action.
- [x] Add **Back to PR** for this handoff. Restore the original server, project, PR, revision, list state, file, scroll and thread. Offer Update if the request advanced.
- [ ] Inspect the round trip with and without attached drafts, without sending a message. Confirm that unrelated chats retain their own selection and notes.

### Task 9: Verify acceptance criteria

**Files:**
- Update: `docs/plans/2026-12-17-pull-request-review.md` (execution checkpoint)
- Modify as needed: `plugins/change-request/detail.js`, `plugins/review/panel.js`, `plugins/review/continuous.js`

- [x] Compare the live result with the original failing click recorded in Task 1. Verify the page opens with no chat on wide and narrow layouts. If reproduction was unavailable, record that limitation.
- [x] Walk the complete list → Changes → Discussions → line → chat → Back → list flow. Confirm preserved reading position, private drafts, stale-revision warning and unchanged checkout.
- [ ] Inspect loading, disabled Review, failed authentication, empty and oversized diffs, rapid request changes and a server switch. Compare local Git, chat PR and page Review controls in both themes.
- [x] ➕ Keep PR actions and Review toolbar controls reachable at 390 and 540 pt. Inspect both widths after the fix.
- [ ] Run `scripts/guardrails.sh` and the separate applicable compile checks from AGENTS.md. Inspect file limits, App fields, size locks, memory accounting and cache eviction during use and at rest. Check rapid Alt+Down switches and dormant plugin behavior.
- [ ] Review upstream host diffs for wiring only. Record unavailable checks and provider limitations. Do not claim live publication, approval or recovery was verified from the preview.

### Task 10: Update documentation

**Files:**
- Modify: `README.md`, `docs/plans/2026-12-17-pull-request-review.md`

- [x] Replace the old Files Changed and drawer instructions with the full-page flow, shared controls and supported provider actions.
- [x] Explain private drafts, Post now, confirmation, revision updates, recovery after partial publication and chat context selection.
- [x] Compare the documented labels with the running app. Update the checkpoint and leave pending verification visible.

## Post-Completion

Provider-side checks require a separately authorized destination and explicit permission to publish. Verify each supported provider’s comment, reply, decision, partial failure and timeout reconciliation behavior there. Record the provider version, permissions and any unsupported operations. Keep real request data and credentials out of the repository.
