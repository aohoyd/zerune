# Forge comments in branch Review

> **Execution:** Use `/planning:execute` for task-by-task execution with fresh subagents if selected.

**Goal:** Read discussions without repeated reloads, post a saved comment in place, and publish selected session comments as a review.

**Architecture:** The CommonJS Review plugin owns the visible selection, cache and confirmation state. The change-request plugin verifies the account and destination and performs Forge operations. Native Rune cards render the controls. The existing comments service owns durable publication records and cross-window claims.

**Tech Stack:** Psychoscript JS, Rust, Rune, opencode-plugin-spec, gh, glab.

**Design:** [Approved workflow and latest playground changes](2026-12-22-forge-comments-design.md)

**Base:** dev@8212c8876

## Overview

Scope this work to **Review → Git changes** on a local checkout with a matching PR or MR. Preserve existing individual actions when discussions are hidden or unavailable. Keep chat attachments, agent findings and standalone request-page drafts private unless the user explicitly acts on them.

The playground demonstrates the interaction. Replace its sample IDs, simulated delivery and fixed colors with live state and theme-aware styling. Leave the playground isolated. No new review verdicts, shortcuts or automatic publication.

## Context (from discovery)

- `plugins/review/forge_comments.js` saves up to eight session entries. Routing releases the live overlay in `plugins/change-request/overlay.js`. An entry can supply a preview and still trigger a full read. **UNVERIFIED at runtime** for real tab switches. Establish the baseline before changing it.
- `plugins/review/local_comments.js` and `continuous.js` project annotations differently. Native session cards and Forge discussions use different renderers. Both need the same actions and identity data.
- `plugins/change-request/publish_comment.js` opens an editable preview even for saved text. It also checks location and ownership and reconciles prior attempts. Preserve those safeguards.
- `plugins/change-request/submit.js` handles request-page drafts. Its GitLab path posts items separately. Branch Review needs a separate submission path for selective bulk publication.
- `ReviewPublication` restricts publishing to the change-request plugin. Its OS claims protect one publication at a time. Keep that boundary.

## Development Approach

- Follow AGENTS.md. Build and inspect the app live. Do not write or run tests, snapshots or scripted assertions.
- Finish each task before starting the next. Preserve existing working-tree changes. Keep fork logic in feature-owned modules and upstream changes to minimal wiring.
- Read the pinned official desktop Review panel and line-comment sources before editing visible behavior. Cite matching source paths in code. Keep the approved Forge controls scoped to Zerune.
- Model each lifecycle with an enum or tagged union and one transition function. Callers perform I/O. Feed completions, cancellation and expiry back as events.
- Keep shared types backward compatible. Keep handwritten files within 800 lines. Update this plan when scope changes.

## Testing Strategy

Build the desktop with `scripts/dev-fast.sh --plugin-hot` for plugin work. Rebuild native code when the host changes. Inspect the running Review panel with local fixture data. Compare it with the playground using the command in Task 8. Never treat a simulated success as proof of provider delivery.

## Progress Tracking

The main session updates the checkpoint at task boundaries and on pause. Mark completed items immediately. Prefix new work with ➕ and blockers with ⚠️. Record the checks actually performed.

## Execution checkpoint

- Plan: docs/plans/2026-12-22-forge-comments.md, base dev@8212c8876, start and current HEAD 8212c8876.
- Preserve unstaged README, web and prebaked records, request page, overlay, publish_comment, branch picker and refs, forge_comments, local_comments, story registration, untracked playground and plan pair. No staged files at start.
- Decisions: muted provider logos, two-click inline confirmation, opt-in selection, selective GitLab submission or staging. No tests or external writes.
- Tasks 1–9 implemented. Desktop, web, clock, examples and 14 guardrails passed (temporary index for story registration). Clippy failed outside changed files. Live fixture: single, continuous, comments only, Discuss, both themes, keyboard confirmation, staging label, grouping notice and 0→3→2→cancel→0. Unverified: real pagination, account switch, TTL, OS memory, contention, actual delivery and recovery. Sweep complete. Phase 1 addressed 3 critical and 5 major issues. Phase 2 addressed 5 major issues. No dismissed or unresolved review findings. Remain uncommitted with plan active.
- Verification: desktop dev-fast knobs,stories and pinned wasm32 builds passed. PowerShell was unavailable, so ran Cargo and the web clock check separately. All 14 guardrails passed using a private index that included untracked Rust additions. Clippy passed 2 of 9 configurations. Remaining diagnostics were outside the changed files. No tests run.
- Repeated focus, selection, stale-location fallback and identity checks after fixes. Unknown IDs kept usernames in both themes. Rechecked staged and interrupted states in playground only. Fixture locations are simulated. No live Forge access.
- Next: use an authorized checkout to verify production placement, pagination, account changes, contention, memory, delivery and recovery. Revisit workspace Clippy separately before archival. Concurrent GitLab edits between the final read and write remain possible.

## Solution Overview

A cached discussion can render immediately. Only a fresh validation can authorize a write. Single posting and batch submission share placement checks and per-source receipts. A batch uses a separate durable record to track the selected sources across provider requests and restarts.

## Technical Details

- **Cache key.** Server, session, worktree, repository, branch, comparison base, request URL, revision and host-scoped account. Store plain data only. Keep the existing eight-entry and byte caps, including metadata. Store disclosure choices by stable thread ID.
- **Single post.** Idle → preparing → confirming → submitting → posted, failed or uncertain. Bind confirmation to source ID, exact text, account, request URL, base/head and resolved location. A completion must match its original operation.
- **Batch.** Selecting → validating → preparing → publishing → reconciling → complete, partial or uncertain. GitLab staging can instead enter awaiting external submission. Persist only after explicit submission. Store the original owner, revision, ordered source IDs, markers, provider IDs and per-item outcomes. Reuse stored comment bodies and placements.
- **Provider support.** Check the authenticated host’s [version metadata](https://docs.gitlab.com/api/metadata/) before choosing the action. The [GitLab Draft Notes API](https://docs.gitlab.com/api/draft_notes/#publish-all-pending-draft-notes) documents selective `ids` starting in 19.7. Omitted IDs can publish unrelated drafts. Unmatched IDs can be ignored.

## What Goes Where

Implementation tasks cover code, live local inspection and documentation. Post-completion lists external checks that require a designated request and permission to publish.

## Implementation Steps

### Task 1: Identify the signed-in author and separate warnings from comments

**Files:**
- Modify: `plugins/change-request/drafts.js`, `plugins/change-request/discussions.js`, `plugins/change-request/overlay.js`
- Modify: `plugins/review/forge_comments.js`, `plugins/review/discussion_cards.js`, `plugins/review/local_comments.js`, `plugins/review/continuous.js`
- Modify: `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs`, `apps/desktop/src/plugin_host/native/custom_diff/annotations/discussion.rs`
- Modify: `apps/desktop/src/session/composer/line_comments/card.rs`, `apps/desktop/src/session/composer/line_comments/projection.rs`

- [x] Reuse the host-specific account lookup. Retain provider author IDs and original usernames for roots and replies. An identity lookup failure must leave discussions readable.
- [x] Match IDs on the same host. Pass optional identity and original author fields through both annotation paths. Show original usernames on hover. Keep real authors in quoted content and **Discuss** attachments.
- [x] Render **You** in accessible blue. Give other authors neutral cards. Keep amber on warning findings and outdated badges. Preserve provider marks, time, reply disclosure and receipt-based **Posted** labels.
- [x] Inspect mixed authors, replies, missing identities and missing lines in light and dark themes. Check both file layouts.

### Task 2: Restore discussions without reloading on each tab switch

**Files:**
- Modify: `plugins/review/forge_comments.js`, `plugins/review/branch_picker.js`, `plugins/change-request/overlay.js`
- Create: `plugins/review/forge_cache.js`

- [ ] Observe repeated switches on an unchanged checkout. Distinguish branch discovery from discussion pagination and record when the loading label appears.
- [x] Extend the current cache. On a matching return, rebind the document and restore records, expansion and reading position. Preserve explicit hide and empty results. Keep oversized entries within budget.
- [x] Verify the host account asynchronously before showing cached threads. If identity is unknown, fetch fresh discussions without using the cache. Skip discussion fetches for 60 seconds after a successful read. Refresh stale entries in place. Keep last good data and offer retry after failure. Manual refresh and successful writes bypass freshness.
- [x] Cancel abandoned reads, coalesce duplicate requests and reject late tickets. Invalidate mismatched owners and revisions. Never display another account’s cache. Reacquire live authority for posting or replying without forcing a full discussion fetch.
- [ ] Inspect rapid Alt+Down switches, hidden discussions, expiry, refresh failure and a changed checkout. Check that fresh returns issue no new discussion reads and show no spinner.

### Task 3: Prepare and confirm an exact saved comment

**Files:**
- Modify: `plugins/change-request/overlay.js`, `plugins/change-request/publish_comment.js`, `plugins/change-request/post.js`
- Modify: `apps/desktop/src/plugin_host/services/comments/reviews/forge.rs`, `apps/desktop/src/plugin_host/services/comments/reviews/publication.rs`
- Create: `plugins/change-request/branch_publication.js`

- [x] Extract reusable preparation and validation from the saved-comment flow. Return an opaque operation reference and display details on preparation. Do not send, upload drafts or open an editor.
- [x] Preserve the local route for hidden or failed overlays. Validate checkout, authorizing account, source text, placement and revision again on confirmation. Abort if any changed.
- [x] Keep the existing explicit general-comment fallback for an invalid location. Show the new destination before confirmation. Keep composition for new notes and replies.
- [x] Reuse claims, delivery markers, receipt lookup and reconciliation. Prevent concurrent sends and stale callbacks. Record an in-flight result against the original owner even after navigation.
- [x] Build the preparation path. Inspect the controls in Task 4. Keep fixture publication disabled in the host and use a read-only projection for local inspection.

### Task 4: Put two-click posting on the native card

**Files:**
- Modify: `plugins/review/local_comments.js`, `plugins/review/continuous.js`, `plugins/review/forge_comments.js`, `plugins/review/locales/en.json`
- Modify: `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs`, `apps/desktop/src/session/composer/line_comments/projection.rs`
- Modify: `apps/desktop/src/session/composer/line_comments/card.rs`
- Create: `apps/desktop/src/session/composer/line_comments/card/forge.rs`

- [x] Supply optional action data for eligible saved comments, including native legacy drafts. Keep callbacks in the plugin. Preserve body-click editing, Resolve, Discuss, overflow and the existing request chooser.
- [x] Use a 24-point icon button with a 16-point monochrome GitLab or GitHub mark in the same muted ink as Discuss. Keep branding in the header. Include the destination in localized tooltips and accessible names.
- [x] On first click, prepare the post. Show the request number, account on hover, cancel control and blue check in the same hit area. Only a second activation on that confirmed source may submit. Route the menu action through the same flow.
- [x] Allow only one confirmation at a time. Cancel on edit, other action, tab or destination change. Suppress duplicate presses while sending. On success keep the reading position, show **Posted** and reconcile the local card with its remote copy.
- [x] Inspect both providers at narrow and wide widths. Check keyboard activation, cancellation and continued access to Discuss. Verify that opening another card cannot confirm the first.

### Task 5: Keep session review submissions recoverable

**Files:**
- Modify: `features/annotations/src/line_comments/review/publication.rs`, `apps/desktop/src/plugin_host/services/comments/reviews/publication.rs`
- Create: `apps/desktop/src/plugin_host/services/comments/reviews/publication/batch.rs`
- Modify: `crates/opencode-plugin-spec/contract.json` and generated bindings including `plugins/opencode.d.ts`
- Create: `plugins/change-request/branch_batch.js`

- [x] Extend the existing provider-only publication boundary with durable session batch operations. Regenerate the contract outputs. Preserve existing records, keys and single-post behavior.
- [x] Validate the approved selection as a unit. Claim the source publications in stable order. Release all claims on conflict or completion. Under the same lock, reread durable status before any single or batch write. Block active, staged, uncertain and confirmed sources across windows and restarts. Await durable intent before sending. Verify author, body and placement for single receipts too.
- [x] Record intent before the first remote write. Persist returned draft IDs and verified receipts incrementally. Make storage updates atomic and scoped to the original session, account and request. Bound record sizes and prune completed state without losing active recovery data.
- [x] On restart or reconnect, reconcile pending drafts and published notes by marker, account, body and placement. Keep uncertain items locked. **Check delivery** performs reads only. Offer a fresh confirmation for verified unsent items.
- [x] Build the affected crates. Inspect recovery after Tasks 6–7. Defer authenticated behavior to an authorized checkout. Never relax fixture guards.

### Task 6: Publish one review through the selected provider

**Files:**
- Modify: `plugins/change-request/branch_batch.js`, `plugins/change-request/provider.js`, `plugins/change-request/post.js`, `plugins/change-request/github_review.js`, `plugins/change-request/gitlab_review.js`
- Create: `plugins/change-request/gitlab_drafts.js`

- [x] Reuse request-page permission checks and provider payload builders where compatible. Preserve standalone draft storage, review verdicts and submission behavior. Keep the existing GitLab quick-action safeguards.
- [x] For GitLab, create private draft notes only for confirmed items. Preserve general notes, diff sides, ranges and revision coordinates. Recover interrupted creation before creating another draft.
- [x] On a verified supporting host, recheck account, MR revision and exact remote draft contents. Issue one `POST .../draft_notes/bulk_publish` with the explicit nonempty list of selected IDs. Reject missing, foreign, changed or duplicate draft IDs. Never retry without the filter.
- [x] On older or unverified hosts, offer **Stage in GitLab** before any upload. Explain that submission there may include other drafts. Open the MR through the existing external-open path after staging. Reconcile on return or refresh. Keep pending drafts **Staged**. Never silently publish individually.
- [x] On GitHub, group inline comments in one comment-only review. Preserve unrelated pending reviews. List general comments separately before submission. Record the review URL and reconcile individual comment URLs for local deduplication.
- [x] Verify each delivered item before marking it posted. Inspect the provider choices, partial completion and unknown delivery locally. Leave real writes to the authorized external check.

### Task 7: Select comments at send time

**Files:**
- Modify: `plugins/review/panel.js`, `plugins/review/forge_comments.js`, `plugins/review/local_comments.js`, `plugins/change-request/overlay.js`
- Create: `plugins/review/forge_batch.js`
- Modify: `plugins/review/locales/en.json`, `plugins/change-request/locales/en.json`

- [x] Add **Review & send** by the matching request badge for eligible session comments. Retain the existing individual post, new comment, reply and request-choice paths.
- [x] Merge saved local comments and legacy drafts by source ID. Exclude resolved notes, posted sources, pending deliveries, findings, replies and standalone drafts. Show staged or uncertain items separately with recovery actions.
- [x] Group by file and include general notes. Show full text, locations, account, destination and revision. Flag invalid placements separately. Never silently change an inline note to a general one.
- [x] Open with zero selected. **Select all** covers eligible items only. Show the selected count. Disable submission until at least one valid item is checked. Cancel leaves all drafts local and restores the reading position.
- [x] Make the checklist the confirmation. Bind the chosen provider action to the reviewed selection. If capability, account, text or placement changes, stop and show the revised selection. Explain separate GitHub posts before submission.
- [x] Show confirmed, staged, failed and uncertain outcomes per item. Refresh once after completion. Inspect selecting two of three, cancellation, re-entry and unchanged private notes in the running app.

### Task 8: Verify acceptance criteria

**Files:**
- Inspect: `apps/desktop/src/stories/prototypes/forge_comments.rs`, `apps/desktop/src/stories/prototypes/forge_comments/cards.rs` and the production files above.
- Update: `docs/plans/2026-12-22-forge-comments.md` with evidence and gaps.

- [x] Build the reference with `cargo run --profile dev-fast -p opencode-desktop --no-default-features --features knobs,stories -- --fixture --playground "Prototypes/Forge comments"`. Compare GitLab, GitHub, staging and interrupted delivery with the actual Review panel.
- [x] Inspect single-file, continuous and comments-only layouts. Verify mixed identities, monochrome actions, blue confirmation, warning badges, editing, replies, Discuss and keyboard focus.
- [ ] Repeat the original tab-switch sequence. Inspect fresh and stale reads, expanded replies, scroll position, manual refresh, large threads, account changes within 60 seconds and sign-out. Verify instant visible switches and bounded retention during use and at rest.
- [ ] Inspect stale locations, changed head, cross-window contention, lost responses and session switches. Check that unchecked comments stay private and only verified receipts remove items from eligibility.
- [x] Run `scripts/guardrails.sh` and check generated contract and plugin outputs. Review file sizes, field limits, 64-bit size locks, memory reporting and host diffs. Run the separate applicable compile checks from AGENTS.md. Record unavailable checks and pre-existing failures.
- [x] Record which paths used fixtures and which used a live provider. Do not mark unobserved external behavior verified.

### Task 9: Update documentation

**Files:**
- Modify: `README.md`, `docs/memory-and-performance.md`
- Update: `docs/plans/2026-12-22-forge-comments.md`

- [x] Replace the saved-comment editable-preview instructions with the logo, confirmation check, cancellation and body-click Edit flow. Describe **You**, Discuss and the distinction between local, staged and posted comments.
- [x] Document selection defaults, GitLab compatibility, GitHub grouping, stale locations and safe recovery. Keep the standalone request-page instructions distinct.
- [x] Document cache scope, bounds, eviction and freshness. Review the final diff for unrelated edits. Update the checkpoint and leave the work uncommitted unless requested.

## Post-Completion

Use designated disposable requests only with explicit permission for external writes. On a supporting GitLab host, leave an unrelated draft on the MR and submit two selected notes. Verify one review at the intended lines and confirm the unrelated draft remains private. On an older host, verify private staging and manual handoff. On GitHub, verify grouped inline comments, separate general notes and pending-review protection.

Check recovery after an interrupted response and restart. Confirm each delivered source has one receipt and no duplicate remote note. Record unavailable hosts or credentials as verification gaps.
