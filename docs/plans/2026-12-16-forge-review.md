# Forge comments in live Git Review

> **Execution:** Use `/planning:execute` for task-by-task implementation with fresh subagents if selected.

**Goal:** Let reviewers choose a useful base, read PR or MR discussions beside local edits and publish selected comments from Review.

**Architecture:** Keep the live Git comparison open. The base picker uses checkout data and the existing branch request watcher. The change-request plugin loads and publishes discussions while Review places them beside local comments.

**Tech Stack:** Psychoscript CommonJS plugins, Rust, Rune Kit, Git, GitHub CLI and GitLab CLI.

**Design:** none

**Base:** dev@a741fd3b3

## Overview

Open **Base** on a branch named `feature/auth`. If the branch has an open MR and two matching remote refs, the picker looks like this.

```text
Search branches…

Suggested
  !142  Fix auth refresh → upstream/main
  origin/feature/auth
  upstream/feature/auth

Local branches
  main
Remote branches
  upstream/main
```

| Action | Result |
| --- | --- |
| Select the request | Choose its target as the base and show remote comments, even if the base already matches. |
| Select a remote copy of the current branch | Use the same merge base as selecting that remote ref manually, including after divergence. Keep uncommitted changes visible. |
| Choose the target directly | Show the request badge beside Base. Let the reviewer turn remote comments on or off. |
| Switch to a different base | Hide the badge and remote discussion. Keep private drafts and published links. |
| Open the comment filter | Show local comments and enabled remote discussions together. Keep navigation available with the file tree closed. |

Keep the existing request board and **Open PR or MR** command available for explicit snapshot review. Leave approvals, bulk reviews and remote resolution changes out of scope.

## Context (from discovery)

- Commit `9be426621` removed the request choice from Git Review. The hosted drawer in `plugins/review/ext_comments.js` still depends on the file sidebar. **UNVERIFIED** in a running build. Reproduce the reported gap before changing the UI.
- `CheckoutAsync` already reads the branch request watcher. Checkout discovery can use the target as its default but returns no request identity. A saved base can override that default.
- `plugins/review/local_comments.js` supplies the count, navigation and cards. Local placement uses saved excerpts. Forge records contain coordinates and need source evidence before Review can move them.
- The publisher claims a hosted record owned by the active session and server. A local finding cannot go straight to that publisher. The current reader also flattens replies.

## Development Approach

Use the repository's build and live inspection workflow. AGENTS.md prohibits writing or running tests. Finish each task before starting the next. Keep fork policy in feature-owned modules and keep host edits to wiring.

Check the official `packages/desktop/plugins/review/panel.js` before editing the UI. Cite it beside shared controls. Preserve persisted keys, existing commands, tool ownership and plugin compatibility. Update this plan if scope changes.

## Testing Strategy

Build the desktop app with `scripts/dev-fast.sh --plugin-hot`. Inspect the running app with a fixture, story or local checkout. Use existing forge conversations for read-only inspection. Stop at publication preview unless the user authorizes a specific external write. Record any cases that could not be observed.

## Progress Tracking

Mark completed items with `[x]`. Prefix new work with ➕ and blockers with ⚠️. Update the checkpoint at task boundaries and on pause.

## Execution checkpoint

- Plan `docs/plans/2026-12-16-forge-review.md`. Base, starting HEAD and current HEAD are `dev@a741fd3b3`. No pre-existing edits.
- Status — Code and documentation implemented. Verification is partial. Keep all changes uncommitted and this plan active.
- Review — Phase 1 addressed 3 critical, 7 major and 7 minor findings. Immutable records also fixed the existing-key acknowledgement issue. Phase 2 addressed 3 major retry issues. No outstanding review findings. Delivery and failure recovery still need live confirmation.
- Builds — Desktop dev-fast with knobs, session-view examples, wasm32 and plugin contract passed. PowerShell and Bun were unavailable. Used direct Cargo and ran web-clock via Node with a process adapter. Git diff whitespace check passed. No tests per AGENTS.md.
- Fixture — Inspected Suggested ordering and search, a branch containing a slash, matching and alternate bases, reselect, hidden file tree, compact layout, refresh control and tab return. The local draft and remote opt-in survived tab switching. Verified shifted, stale, repeated and missing source excerpts, replies grouped with their root, general discussion, filtering, navigation and draft attachment. Opened offline GitHub and GitLab previews. Checked cancellation and a duplicate outside the patch. No external writes.
- ⚠️ Guardrails passed 13 of 14. The existing `apps/agent-engine/src/codex_*` folder rule failed. Architecture reports 93 of 94 App fields. All nine Clippy groups failed. No final diagnostics referenced a changed file.
- Remaining — Check real CLI reads, retargeting and stale aliases, multiwindow and restart behavior, agent findings, the hosted board and exact switch latency. For authorized live publication and recovery checks, use a designated PR and MR. The offline fixture cannot establish these results.
- Agreed direction is one live Git comparison with optional forge discussions. Keep standard merge-base semantics for all shortcuts.

## Solution Overview

The request row performs two actions. It selects a ref and enables discussion for that request. A plain ref selects only the comparison. Keep the target in its ordinary group unless that exact ref has its own remote suggestion.

Use the existing base preference per repository and branch. Keep discussion visibility per session and request. Start hidden on an ordinary match. After leaving the target, require another explicit action to show comments. Never change the working branch or fetch Git refs when opening the picker.

## Technical Details

- Match the source checkout, source branch, destination repository and full target ref. Accept a local alias only when it represents the same destination and verified tip. If a target is ambiguous or missing, omit the request shortcut. Keep other suggestions available.
- A matching base permits discussion. It does not prove that the local file includes the published lines. Verify each location independently against the request revision and live source.
- Model discussion as `Unavailable`, `Hidden`, `Loading`, `Visible` or `Failed`. Give each state only its valid data. Use one pure transition function for selection, toggle, refresh, result and owner changes. The caller performs I/O and redraws.
- Scope work to the window, server, session, checkout, branch, request and comparison revision. Discard stale completions. Preserve the original owner for publication acknowledgements. Bound retained data and release inactive views.

## What Goes Where

Tasks 1–2 deliver the picker independently. Tasks 3–5 add reading and navigation. Tasks 6–7 add publishing and replies. Tasks 8–9 cover live verification and documentation.

## Implementation Steps

### Task 1: Expose the resolved branch request

**Files:**
- Modify `apps/desktop/src/plugin_host/native/diff/branch_base.rs`, `features/review/src/branch/checkout.rs` and `crates/opencode-plugin-spec/contract.json`.
- Regenerate `plugins/opencode.d.ts`, `crates/opencode-plugin-spec/docs/api.md` and affected generated bindings.

- [ ] Inspect the current Git Review toolbar and hosted drawer with the sidebar open and closed. Record the baseline.
- [x] Return optional request metadata from checkout discovery with refs. Include forge, number, title, URL, source, target repository, branch and matched refs. Keep the default base separate.
- [x] Reuse the sidebar watcher for open and draft requests. Verify source repository identity and refresh settled metadata on explicit recheck. Invalidate discovery when the watcher resolves, retargets or closes a request, even if Git refs stay unchanged.
- [x] Return enough remote information to match complete branch names, including slashes. Preserve existing discovery limits and callers without request data.
- [ ] Build and inspect a fork checkout, a stale local target and a checkout without a request.

### Task 2: Add Suggested to the base picker

**Files:**
- Modify `plugins/review/branch_refs.js`, `plugins/review/branch_picker.js` and `plugins/review/locales/en.json`.

- [x] Put the matched PR or MR first. Give it a distinct action ID so selecting an already active base can still enable comments.
- [x] List existing remote-tracking refs for the exact current branch. Put the tracking remote first and sort the rest by remote name. Exclude symbolic refs.
- [x] Remove promoted refs from ordinary groups by full ref. Preserve search, checked state and branch preferences. Hide empty groups and omit suggestions on detached HEAD.
- [x] Revalidate the owner and request after the picker closes. Save the actual target ref and wait for the comparison to switch before showing discussions.
- [ ] Inspect multiple remotes, a slash in the branch name, no matches and a previously saved base. Confirm opening the picker leaves the comparison intact.

### Task 3: Toggle discussions without switching documents

**Files:**
- Create `plugins/review/forge_comments.js` and `plugins/change-request/overlay.js`.
- Modify `plugins/review/workflow.js`, `plugins/review/branch_picker.js`, `plugins/review/panel.js`, `plugins/review/locales/en.json` and `plugins/change-request/init.js`.

- [x] Add a compact PR or MR badge beside Base in both header layouts. Expose a pressed state and accessible Show or Hide remote comments labels. Include state changes in memo keys.
- [x] Route the suggestion and badge through the same transition function. Keep the selected file, scroll position, reading mode and local drafts when toggling.
- [x] Add an independent discussion reader to the existing contract. Allow metadata and discussions to load when patch data is unavailable. Reuse provider loading without selecting a hosted source, changing the pinned request or rebinding local comments.
- [x] Fetch only on enable or refresh. Show loading, empty and retry states. Cancel abandoned work where supported and reject late results.
- [ ] Inspect a slow request while switching tabs, bases and windows. Confirm local Review remains usable after a CLI or authentication error.

### Task 4: Map forge threads to the live comparison

**Files:**
- Modify `plugins/change-request/discussions.js`, `plugins/change-request/overlay.js` and `plugins/review/forge_comments.js`.
- Create `apps/desktop/src/plugin_host/services/comments/reviews/forge.rs`. Wire it through `apps/desktop/src/plugin_host/services/comments/reviews.rs` and `crates/opencode-plugin-spec/contract.json`. Regenerate affected bindings.

- [x] Preserve GitHub review roots and reply IDs, GitLab discussion IDs, author, permalink, original revision, paths, side and inclusive range. Keep general discussion and review summaries. Preserve existing hosted readers.
- [x] Extract the original excerpt from verified forge source or patch data. Keep outdated records with their original coordinates when that evidence is unavailable.
- [x] Reuse the source lookup in `features/review/src/context.rs` and the placement rules in `apps/desktop/src/plugin_host/services/comments/reviews/local.rs`. Accept verified coordinates or a unique full excerpt in the correct source. Handle renames and both sides.
- [x] Keep ambiguous, deleted and unavailable locations in the discussion list with an explanation and forge link. Re-evaluate placement after local edits without modifying the original thread.
- [x] Inspect a shifted line, repeated text, a multiline deletion and an older revision. Confirm no thread jumps to unrelated code.

### Task 5: Share the existing comment controls

**Files:**
- Modify `plugins/review/local_comments.js`, `plugins/review/continuous.js`, `plugins/review/forge_comments.js`, `plugins/review/ext_comments.js` and `plugins/review/locales/en.json`.

- [x] Merge enabled discussions into the displayed session's comment model. Namespace remote IDs by request and thread. Count a thread once and reconcile posted copies with their local originals.
- [x] Use the same ordered collection for the count, filter, file list, inline cards and previous or next navigation. Keep general and unmatched threads accessible with zero changed files.
- [x] Show the forge, author and ordered replies. Keep remote actions separate from local edit, delete and resolve actions.
- [x] Reuse **Attach to chat** with the original request, revision and location. Add the comment only to the current composer's draft.
- [ ] Inspect Single file and Continuous in split and unified layouts. Close the file tree, navigate comments, then hide remote comments while a remote thread is selected.

### Task 6: Publish a selected finding or general comment

**Files:**
- Modify `plugins/review/forge_comments.js`, `plugins/review/local_comments.js`, `plugins/change-request/publish_comment.js`, `plugins/change-request/post.js` and both plugins' `locales/en.json`.
- Modify `apps/desktop/src/plugin_host/services/comments/reviews/forge.rs`, `apps/desktop/src/plugin_host/services/comments/reviews/publication.rs` and `features/annotations/src/line_comments/review/publication.rs`. Update the contract and regenerate any changed bindings.

- [x] Offer **Post to PR** or **Post to MR** on eligible local drafts and agent findings. Provide **New comment** for general discussion. Keep Save and Attach private.
- [x] First persist a stable mapping for each distinct post or reply across retries and restarts. Preserve remote replies when merging the published copy. Prepare a hosted publication tied to the source ID, owning session, server, URL and snapshot. Preserve the local record and its resolution. Reuse the hosted claim, lock and receipt path without changing the active review binding.
- [x] Map the selected range back to the current forge patch. Verify repository, base, head, path, side and range before submission. For ambiguous or local-only lines, offer an explicit general comment or cancellation.
- [x] Preview the editable body, destination and location. If the destination changes, require a fresh preview. Reconcile uncertain submissions before retrying. Refresh on confirmation and show the posted link.
- [ ] Inspect preview and cancellation with a human draft, an agent finding and an unpushed line. Check that the local text survives.

### Task 7: Reply to existing threads

**Files:**
- Modify `plugins/review/forge_comments.js`, `plugins/change-request/discussions.js`, `plugins/change-request/post.js`, `plugins/change-request/publish_comment.js` and `plugins/change-request/locales/en.json`.
- Extend the hosted publication destination in `apps/desktop/src/plugin_host/services/comments/reviews/forge.rs` and `features/annotations/src/line_comments/review/publication.rs`.

- [x] Bind replies to the GitHub review root or GitLab discussion. Verify provider support before exposing Reply. Use **New comment** for unthreaded conversations.
- [x] Preview the parent and destination. Preserve the parent ID across retries and use the same publication protections as Task 6.
- [x] Preserve unsent text on failure. If the thread disappears, explain why posting stopped. Never redirect a reply to general discussion.
- [ ] Inspect reply preview, cancellation and tab switching with an existing thread on each available forge.

### Task 8: Verify acceptance criteria

**Files:**
- Update the execution checkpoint in `docs/plans/2026-12-16-forge-review.md`.

- [x] Repeat the baseline workflow in the running desktop app. Walk through each Overview action, including enabling comments when the base already matches.
- [ ] Inspect a fork with identical branch names, a retargeted request, detached HEAD and a missing remote. Verify the badge follows the actual destination.
- [ ] Check rapid Alt+Down switches, separate windows, session ownership, restart, draft retention and the existing request board. Confirm hidden discussions cause no recurring forge calls.
- [ ] Run `scripts/guardrails.sh`, `scripts/clippy.sh`, `cargo check -p session-view --examples` and `pwsh scripts/web.ps1 -Check`. Record failures and unavailable platforms separately.
- [x] Review memory bounds, active and idle eviction, retained byte reporting, size limits and the final host diffs. Record remaining live checks.

### Task 9: [Final] Update documentation

**Files:**
- Modify `README.md` and `docs/plans/2026-12-16-forge-review.md`.

- [x] Document Suggested, the target badge, CLI prerequisites, private drafts, public posting and how to find outdated comments.
- [x] Record observed results and unresolved checks. Keep the plan active while implementation remains incomplete.

## Post-Completion

With explicit authorization for a designated GitHub PR and GitLab MR, publish an inline comment, general comment and reply. Inspect each destination on the forge. Confirm refresh and restart show each post once. Record any unavailable forge or unverified write path.
