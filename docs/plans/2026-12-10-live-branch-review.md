# Live branch review and session comments

**Goal:** Review the combined result of branch commits and local edits, and keep a finding actionable even when its location falls outside the displayed patch.

**Architecture:** Extend the existing Branch changes source and the Review plugin. Let the session own local review threads and project their locations onto the currently displayed diff. Keep hosted request snapshots available through their dedicated entry points.

**Tech stack:** Psychoscript CommonJS, Rust desktop host, plugin service contracts, Git.

**Design:** none (agreed in conversation)

**Base:** dev@83dcaeac3

## Overview and context

Today `plugins/review/panel.js` already recognizes branch mode, builds its picker from the available sources and adds a separate request choice. Its empty state and file navigation depend on diff rows. `plugins/review/ext_findings.js` exposes an agent tool requiring a request snapshot and accepting general or in-hunk placement. Extending only the picker would leave both off-diff findings and ordinary local review sessions unsupported.

## Development approach

Work through the following tasks in order. Check off each task after exercising its normal entry point. Follow the repository's build-and-run verification policy. Read the corresponding official source before changing visible behavior and cite it at the wiring site. Keep fork policy in Review-owned modules and represent interaction and async loading phases with explicit states, events and returned effects.

### 1. Supply a live branch comparison with an explicit base

- [x] Trace `Diff.Open`, `Sources`, the diff provider and file-content loading from `plugins/review/panel.js`. Verify which providers accept an explicit base. For a local checkout, extend the repository-side comparison where necessary. For remote sessions use a capable repository-side provider or show the capability as unavailable. Never read a same-named local checkout on behalf of a remote session.
- [x] Enumerate local and remote-tracking branches and resolve the selected ref to a merge base with HEAD. Compare that tree to the current working tree, covering staged, unstaged, added and deleted paths, including nonignored untracked files. Use the same comparison for totals, file list, patch and full-file view.
- [x] Recompute on existing worktree/index and ref invalidations, including commits and branch switches. Key async results by checkout and comparison generation so a late result cannot overwrite a newer selection. Bound retained comparison data.
- [x] In a disposable diverged checkout, compare the rendered result with the actual branch edits. Include a staged edit subsequently changed again on disk and a base-only commit.

Provider verification on macOS used a disposable diverged Git checkout. The native reader returned the committed addition, the final working copy of a staged-then-edited caller, a deletion and the nonignored untracked file. The base-only commit and ignored file were absent. The staged diff survived the read, including with a split index. The desktop rendered the diverged checkout with the committed addition, untracked file and the final working-copy text in the caller hunk. The base-only commit did not appear.

### 2. Wire the source and base pickers

- [x] In `plugins/review/panel.js` and `ext_requests.js`, remove MR/PR from session source choices. Preserve Git changes, session/turn choices, saved valid source preferences, existing tool modes and dedicated hosted request commands. Check both header layouts and a restored session.
- [x] Beside Branch changes show the actual base as a searchable branch button. Remember an explicit choice by repository identity and checked-out branch. Resolve defaults in order: valid remembered choice, known open request target for this branch, usable remote default different from the current branch, then **Choose base**. Use known request metadata opportunistically. Opening Review must work offline.
- [x] If a selected ref disappears or has no common ancestor, explain the state and keep the picker usable. Verify switching bases during loading, reopening the same branch and switching to another branch or linked worktree.

Desktop verification used an isolated local OpenCode server and a disposable divergent checkout. The source menu listed Git, Branch and Last turn. The searchable base dialog listed local and remote-tracking branches. Selecting a different base updated both the header and the diff. The collapsed header restored the explicit choice after relaunch. Deleting that ref showed its missing-ref notice and selected the usable remote default. Switching branches cleared the notice.

### 3. Give local threads a durable session owner

- [x] Extend the existing annotations persistence and Comments service (`features/annotations/src/line_comments/review.rs`, `apps/desktop/src/plugin_host/services/comments/reviews.rs`). Use the routed session and repository identity for local ownership. Keep existing request snapshot references, publication eligibility and serialized records readable. Local review actions write locally.
- [x] Represent general, file-only, and side-aware line/range placements with the applicable path, original location and excerpt. Preserve thread identity, authorship, severity and resolution across source changes and restarts. Validate repo-relative paths and ownership on writes and navigation.
- [x] Project a line placement inline only on a confident match. Keep the original excerpt and location for ambiguous, missing or deleted targets. Resolve explicitly.
- [x] Exercise restart, rename, duplicate excerpts and removal of the original lines through the completed UI in task 6.

Desktop and wasm checks compiled the local service and its persisted model. All 13 repository guardrails passed.

### 4. Render and author comments independently of diff hunks

- [x] Adapt `plugins/review/ext_comments.js`, `panel.js` and the native annotation adapter. Join changed paths with paths having active threads. Keep actual diff totals accurate. An empty diff can still show comments.
- [x] Render each thread once: inline on a matching hunk, under the file for other file placements, or under **General comments**. Give comment-only files a count and navigable row. Reveal an available source location, or display the stored excerpt when navigation cannot resolve it.
- [x] Expose authoring on an unchanged file or line through the existing file view as well as within Review, plus general comment creation and resolution. Verify creating a comment on a file absent from the patch before any other thread references that file.

A live headless desktop run opened an untouched file, saved a file comment, and showed the new file row, count, comment body and Resolve action in Review. A second run selected a source line, saved the excerpt, edited the working copy and reopened the session. The same comment appeared inline on the new hunk. File navigation respects the session folder boundary. For a finding above a nested session folder, Review keeps its original location and excerpt.

### 5. Connect agent reviews and ordinary chat

- [x] Extend the existing review invocation and `add_review_comment` path through `plugins/review/ext_findings.js` and `apps/desktop/src/session/agents/review_findings.rs`. Bind an explicit local review request to the initiating session and selected comparison. Accept general, file and out-of-hunk line findings. Preserve validation for hosted snapshot calls. Deliver results to the initiating owner even if the visible tab changes.
- [x] During ordinary chat, provide **Add to review** for an individual finding. Pass its text and available location to the same local thread creation path. Bind the resulting thread to the stable source message and finding identity. Repeated clicks, retries and reopening chat reveal the same thread via **Open in review**. Allow promotion without a known path.
- [x] Exercise an agent review and ordinary chat with two findings in one response. Confirm each promoted finding opens its own thread and that unpromoted chat findings stay in chat.

Verified with an isolated desktop, server and agent journal. The active composer received the review reference. An actual sidecar tool request submitted an out-of-hunk line finding while another session was visible and received its persisted ID. Separately, a recorded assistant reply supplied two findings. Promoting one left the other in chat. Both could then be opened by their original IDs across restarts. These runs exercised tool delivery without invoking a paid model.

### 6. Verify the complete workflow and update documentation

- [x] Build and launch desktop. On a committed feature branch with a clean checkout, open Branch changes and pick a base. Ask the agent to review. Follow a finding into an untouched caller, edit it and watch the caller acquire a hunk before committing. Switch base and source, reopen the session and resolve the original thread.
- [x] Exercise Git changes, hosted request opening and existing snapshot comments, no usable base, empty diff with general comments, and offline operation. Run `scripts/guardrails.sh` plus relevant desktop/web build checks for changed shared interfaces. For edited caches or polls, perform the repository memory and invalidation checks.
- [x] Update the README paragraph that currently directs users to MR/PR in the picker. Document the base precedence, manual override and how review findings differ from ordinary chat promotion. Record runtime coverage and outstanding platform limitations when implementing.

Verified on macOS with isolated profiles, a real localhost OpenCode server and a disposable divergent checkout. After selecting a line in an unchanged caller, its thread survived relaunch and appeared inline when a local edit brought that line into a hunk. Renaming the file, duplicating the excerpt, and removing the original text each preserved the original location and excerpt in Review. Resolving the thread removed it from the active list across a further relaunch. A general comment remained visible on an empty Git diff and on a branch with no usable default. The branch and base checks used only local refs. The dedicated hosted request command opened a GitHub diff and its five existing comments in the expanded drawer after relaunch.

Native desktop and pinned-toolchain WebAssembly checks passed, as did all 13 repository guardrails. Two isolated macOS dev-fast headless launches reported 330 MB physical footprint and 31 MB live heap with Review closed, and 324 MB and 33 MB with Git Review open. Both footprints exceed the 200 MB target for an active app. The monitor explicitly disables JSON trace export in headless mode, so an exported memory breakdown and release-window measurement remain unverified. Windows, Linux, and GitLab runtime behavior were not exercised in this pass.

The final sweep retained manual base choices on detached checkouts, preserved the primary file watcher if optional Git watches fail, and restored selected resolved findings in narrow Review. Open-thread listing filters resolved records before projection. Review Git commands clear inherited checkout overrides, verified with two different repositories. The final desktop build, WebAssembly check and guardrails passed. The detached-choice, watcher-failure and narrow resolved-thread fixes received source review without a separate runtime drill.
