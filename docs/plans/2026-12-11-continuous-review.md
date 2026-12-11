# Continuous review with expandable comment context

**Goal:** Read changes and discussions across files in one scrollable Review panel, with the existing Single file mode available.

**Architecture:** Keep toolbar, tree and session comment ownership in the Review plugin. Extend the native diff document’s virtual rows to project changed hunks and comment excerpts into one viewport. Both reading modes share the comparison, thread identities and companion navigation.

**Tech stack:** Psychoscript JS, Rust, Rune and opencode-code-view.

**Design:** [Continuous review notes](2026-12-11-continuous-review-notes.md)

**Base:** dev@4cb09b8ce

## Development approach

Build in the order below and verify each slice in a running desktop session. Follow the repository’s build-and-observe convention. Compare the toolbar and header with the current app and its official Review source before editing. The million-line paging design and branch-reader limit changes are deferred in the design notes.

### 1. Resolve comment anchors against their comparison

**Files:** `features/review/src/{file_text,engine,lib}.rs`, `apps/desktop/src/plugin_host/services/comments/reviews/local.rs`, `plugins/review/{local_comments,init}.js`, and the code-view full-text cache.

- [x] Start from stored session threads and file notes, including placements that lack a projected annotation. Resolve each line anchor using its saved side, path, inclusive range and excerpt. Accept an exact location on a verified snapshot or a unique content match on refresh. Keep ambiguous, missing and unverifiable placements discoverable under their file with the saved excerpt and reason. General threads stay in Comments.
- [x] Resolve Git sides from the actual uncommitted comparison, Branch sides from the selected merge base and corresponding working snapshot, and Last turn sides from captured turn data. Use the side-specific path for deletions and renames where available. If Last turn lacks historical context, show the saved excerpt and limit expansion to verified text.
- [x] Replace the path-only latest-request slot for this workflow with bounded, deduplicated context reads. Include session, comparison generation, side, path and requested interval in request/reply validation. Reuse snapshot text first. Discard obsolete completions on refresh or base switch. Bound cached bytes and entries, support active and rest eviction and account for retained memory.
- [x] Verify two simultaneous excerpts on different files/sides, a base switch during loading, a moved unique excerpt, duplicate text, and a Last turn comment after a worktree edit.

**Observed:** Desktop build and compile check passed. Concurrent old/new excerpts relocated to lines 6 and 48. A duplicate, a missing source and an obsolete base excerpt remained unplaced. Last turn without captured text reported unavailable.

### 2. Build the continuous document from displayed ranges

**Files:** `crates/opencode-code-view/src/diff/{state,view,nav}.rs`, the native session diff host and `plugins/review/panel.js`.

- [x] Under each file header, order references to original hunks and verified source excerpts by physical location. Preserve canonical patch hunk indexes for existing callers. Support a file with zero hunks and a file-level comment with no source range.
- [x] Pad anchored regions with three lines above and below, clip to available source, merge touching intervals on each side, and reuse overlapping hunk rows. Render each discussion once, including when its anchor crosses a hunk edge. Preserve physical coordinates in Unified and Split. Only pair sides where the comparison supplies a mapping.
- [x] Add explicit Single file and Continuous reading modes to native session state. Keep Single file as the initial desktop choice. Continuous uses one virtual viewport, the existing file order, sticky headers, expanded files and folded unchanged context. At narrow widths, keep the existing accordion for the default reading experience. When the user selects Continuous, both wide and narrow hosts render the same native multi-file viewport. Resizing preserves the reading mode, top visible line, filter and folds.
- [x] Verify overlapping threads, a zero-hunk file, a deleted-side range and the same projection in Unified and Split. Confirm that the comparison’s Git totals exclude comment-only excerpts.

**Observed:** Desktop built and displayed a real branch comparison in both Unified and Split. The overlapping hunk/excerpt discussion appeared once. Folding two changed files exposed a comment-only README at line 7 with lines 4–10 visible, while Git totals stayed at +40/−40. A deleted file displayed its thread at old line 2 in both layouts. The width-transition check is tracked in step 6.

### 3. Filter discussions and expand neighboring context

**Files:** `plugins/review/{init,panel,local_comments}.js`, plugin locales, `crates/opencode-code-view/src/fold.rs` and its diff state, chrome and navigation modules.

- [x] Provide one **Show comments** toggle. Off includes changed hunks and commented unchanged excerpts. On includes commented hunks, excerpts and file-level threads. Use the same eligible files for the tree and previous/next actions. Preserve the Comments drawer, including its general threads and empty state.
- [x] Derive omitted intervals between displayed ranges, including file boundaries. A comment in the middle of a gap creates two independently expandable intervals. Identify each gap by comparison, file, side and the original boundaries between its bordering displayed ranges (including file edges). Store the counts revealed from the top and bottom separately. Both arrows update those counts against the same key through full expansion and refolding. Route context reads from gutter arrows and navigation through the side- and revision-aware interval reader in step 1. Reveal from the activated edge in bounded steps, preserve the line under the pointer and keep a refold control after the interval opens fully.
- [x] Give Show comments precedence over Show all lines. In filtered mode, Show all lines may expand adjacent unchanged context up to an excluded hunk. A hidden uncommented hunk remains hidden. Keep filtered expansion separate so turning the filter off restores the prior unfiltered state.
- [x] Verify top, middle and bottom gaps in both toggle positions. Alternate repeated clicks from both edges and verify each click retains the lines already revealed. Fully open, refold and reopen the same gap. Cross the filter with Show all lines in Unified and Split. Repeat on a comment-only file.

**Observed:** Desktop Unified and Split. Alternating gutter actions expanded the interval between README excerpts at lines 4–10 and 61–67. Refolding restored the excerpts. Reopening revealed 20 lines. Filtered Show all showed 105 README lines while the unrelated changed hunk stayed hidden.

### 4. Route navigation and chat through physical anchors

**Files:** `features/review/src/{focus,lib}.rs`, `apps/desktop/src/plugin_host/native/diff.rs`, its companion and reveal modules, the review plugin and composer review attachment integration.

- [x] Give tree, previous/next, drawer, keyboard and agent navigation one mode-aware reveal operation. Pass the saved side/range for file notes. In Continuous, expand and scroll to the destination while retaining the multi-file document. Passive scroll only updates the tree highlight on file transitions.
- [x] On refresh restore the reading mode, surviving folds and top visible file/side/line plus offset. Fall back to the file header or nearest surviving file. Validate an explicit agent target before changing UI state. Clear Show comments only if it hides a valid destination, then rebuild and scroll before acknowledging success. Stale or unavailable requests preserve view and draft selection.
- [x] Extend the existing hunk descriptor with a backward-compatible alternative for same-side physical source ranges. Carry comparison identity, side, path, range and content evidence. Use it for gesture capture, send-time revalidation and agent reveal on unchanged or comment-only files. Freeze accepted text through queue and retry. Existing serialized hunk descriptors continue to resolve using their original indexes.
- [x] Verify refresh while reading the second file, drawer navigation to an unchanged line and a filtered agent jump. Select a comment-only excerpt, queue it, edit it and retry. Verify frozen prompt text, exact/stale/unavailable navigation and preservation of an unrelated draft selection.

**Observed:** Clicking the production Comments drawer row in an isolated live desktop brought physical line 7 of a comment-only README into the viewport. A real gutter selection produced a composer chip and a source descriptor. Revealing a different filtered-out hunk returned exact and preserved the original descriptor. Inserting 80 lines into an earlier file kept the README line at y=720 before and after refresh. A parked sidecar queue retained its 1,528-byte envelope after an edit and relaunch. Repeating the reveal with the saved reference returned stale. Code inspection confirmed that dispatch and retry reuse the stored envelope. Model dispatch and retry were not exercised in this observation.

### 5. Finish file headers and Viewed state

**Files:** `crates/opencode-code-view/src/diff/chrome.rs`, session review state and plugin toolbar.

- [x] Match Rune’s toolbar and file-header styling. Put the right-aligned Viewed checkbox beside the disclosure control as an independent focusable action, including in the sticky header. Preserve normal header drag behavior.
- [x] Store marks outside rebuilt per-file UI. Scope them by session, logical comparison and file path, with a fingerprint of that file’s patch. For comment-only files fingerprint verified excerpt content and anchors. Keep Viewed unavailable until there is verifiable content on a comment-only file. Bound retained marks and discard obsolete entries.
- [x] Verify keyboard and pointer toggles, folding, source/base switches, refresh and reading-mode changes. Editing one file clears its mark while an unaffected file keeps its mark within the same comparison.

**Observed:** Pointer and Space toggled Viewed independently of the fold. A sticky checkbox updated its mark. Folding and switching Single file → Continuous preserved the mark. With two marked files, editing one cleared only that file; switching the branch base cleared obsolete marks. Adding a second anchor to an unchanged README cleared its Viewed mark while an unrelated file stayed checked. Desktop build and all 13 guardrails passed.

### 6. Verify and document

**Files:** README.md, this plan and the existing desktop build and guardrail scripts.

- [x] Build and observe Git, Branch and Last turn. Cover both reading modes, both diff layouts, wide and narrow panels, session switches and live edits. Resize wide → narrow → wide while reading a partially expanded gap in Continuous with Show comments active. Verify the same file, line, filter and expansion on return. Switch back to the default mode at narrow width and verify the accordion. Compare existing Single file interactions with the baseline.
- [x] Compare scroll frame times and private memory on a representative multi-file patch. Check for whole-panel rebuilds during scroll, duplicate patch storage and unbounded retained context. Record measurements and run repository guardrails.
- [x] Document the toggle, context arrows, historical fallback, chat attachment behavior and Viewed policy. Keep million-line paging in the linked deferred notes.

**Desktop observations.** On a filtered README excerpt, expanding downward revealed lines 11–30. At 1600 → 550 → 1600 → 550 points, line 17 stayed 4 points below the viewport top, retaining its expanded context. Turning Continuous off at narrow width restored the accordion. An edit above the review also preserved this anchor and expansion. Clicking the production Comments drawer row for README line 7 brought its annotation from outside the viewport into view. A second session opened in Single file and returning to the first restored Continuous. The source picker retained Continuous for Git, Branch and Last turn. When Last turn lacked historical file text, the UI displayed the original excerpt with its reason.

**Performance observation.** Dev-fast macOS offscreen desktop, 1600 × 900 points, 100 changed files, 2,000 hunks and 200 findings. With the same wheel input centered over the diff and 1,800 samples during 30 seconds, the archived Single file build recorded CPU frame p95/p99 of 7.66/10.29 ms and 377 MB of private memory. Continuous recorded 8.17/11.14 ms and 390 MB. Mid-run captures confirmed actual scrolling. The frame traces recorded 90 and 91 commits respectively and the Git trace recorded zero command starts in either scroll interval. In the baseline selection-drag workload the archived build recorded 7.26–7.40/16.13–16.55 ms and 352–353 MB across two runs. The updated Single file build recorded 7.87–7.88/17.55–17.96 ms and 355–359 MB. Both builds exceed the repository’s 200 MB active-memory target on this workload. Frame timings are CPU-side and machine-specific. Inspection confirmed the projection references canonical hunks and bounds its retained context. Larger-diff paging remains deferred.

**Verification.** Desktop dev-fast build, compile check and all 13 repository guardrails passed. Queue/retry verification inspected the frozen envelope and retry path as recorded in step 4.

**Reviewer follow-up.** With a 164-point file discussion above README line 64, that line stayed 123 points below the viewport top across a wide → narrow → wide resize. At the inline anchor limit, later threads remained under their file with the saved line, excerpt and body. Direct focus revealed an uncommented file while filtering. Scrolling, toolbar arrows and keyboard navigation followed the same order through an unchanged commented file. Narrow Continuous showed the empty state on a clean checkout and the failure reason and retry action on a failed branch read.

Failed gutter reads retained prior context and exposed an independent retry and refold action. A repeated excerpt at its saved coordinates resolved with matching full-source or immutable Git revision evidence. A changed snapshot with multiple matches stayed unplaced.
