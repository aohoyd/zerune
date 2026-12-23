# Review selection highlighting

> **Execution:** use `/planning:execute` to implement this plan task-by-task with fresh subagents.

**Goal:** Show the current hunk or comment in desktop Review, preserving diff colors and the exact code range each comment references.

**Architecture:** Keep one navigation target per displayed comparison in the existing Review state. Treat reveal as a one-time effect. Use native row decoration for the hunk and gutter, and the card renderer's own accent for the selected card.

**Tech Stack:** Rust, Rune, Rune Kit, opencode-code-view, opencode-feature-review and CommonJS Review plugins.

**Design:** [docs/plans/2026-12-23-review-selection-design.md](2026-12-23-review-selection-design.md)

**Base:** dev@b590c76cc

## Overview

The current local plugin can forget a comment as soon as its file becomes active. Some views already ring a focused card. The diff tracks text selections and commented lines separately. Neither can identify the unique navigation target.

Deliver a stable highlight in single-file, continuous and comments-only desktop Review. Cover session and request documents, local drafts, agent findings and forge discussions. Use existing navigation events. Coordinate with keyboard navigation work before adding a target type. Keep keyboard bindings, publishing, persistence and the prototype gallery outside this change.

## Context (from discovery)

- `plugins/review/local_comments.js` resets a fulfilled file request in `model`. Its `picked` record also drives comment navigation. `request_threads.js` distinguishes a selected thread from a request to reveal it.
- `plugins/review/continuous.js` builds annotations and restricts `focusedDraft` to comments mode. Multiple cards can share one source row.
- `apps/desktop/src/plugin_host/native/diff/companion.rs` resolves **Attach hunk** against the original patch. Displayed context and virtual row indices can change independently.
- `crates/opencode-code-view/src/diff/view.rs` calls `decorate_notes_row` before `LineNotes::decorate_diff`. A decorated row can include a tall card. The code band needs separate bounds.
- `custom_diff/annotations.rs::from_props` returns `None` without `onAnnotation`. In that case `custom_diff/render.rs` builds a viewer without notes. Hunk rendering must still work.
- `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs` contains `mark_focus`, draft prioritization, row hooks and versioning. `apps/desktop/src/session/composer/line_comments/card.rs` already chooses the correct ink.
- The visual reference is local, uncommitted playground work under `apps/desktop/src/stories/prototypes/review_selection` and its sibling `review_selection.rs`. All essential values appear in the design. Production must build without stories.
- At Rune `b91bd98`, `crates/rune-kit-core/src/diff/view/rows.rs` builds numbers in private `View::number`. It chooses ink from selection or line kind. The public row hook receives a finished row. `state/nav.rs` chooses hunk jumps relative to the viewport and returns a boolean. Neither result alone provides a stable target or a per-cell ink override.

## Development Approach

- **Testing approach** — Use builds and live inspection only. AGENTS.md prohibits writing, fixing or running tests. Do not convert fixtures or stories into assertions.
- Finish each task before starting the next. Keep fork behavior in feature-owned modules. Add only short wiring to upstream hosts and cite the corresponding official source there.
- Preserve other embedders through default hooks. Keep files within 800 lines. In particular, `features/review/src/session/mod.rs` already has 796 lines.
- Update the plan if scope changes. Preserve unrelated work and keep the prototype separate.

## Testing Strategy

Build with `scripts/dev-fast.sh` for the desktop application. Use a disposable local comparison with additions, deletions and comments. Inspect the running Review tab after each user-visible change. For a visual reference, when the local story exists, run:

```sh
cargo run --profile dev-fast -p opencode-desktop --no-default-features --features knobs,stories -- --fixture --playground "Prototypes/Review glow" --variant 3
```

In that story, N/P move between cards and C switches to the diff. Compare the result with production Review. The sample has no old-side comment or split layout. Inspect those separately in the app. No external posting is necessary.

## Progress Tracking

Mark each finished item immediately. Prefix new tasks with ➕ and blockers with ⚠️. Keep one execution checkpoint. Record changes to the plan, remaining checks and the next action at each task boundary.

## Execution checkpoint

- Plan `docs/plans/2026-12-23-review-selection.md`. Base, start and current HEAD `dev@b590c76cc`.
- Preserve initial unstaged story registration edits, untracked review_selection.rs and interactive.rs, and the two plan documents. Nothing staged at start.
- Review covered the color contract, optional notes, renderer dependency and navigation. Use live checks only. No publishing or commits.
- Tasks — Implementation and README complete. Keep the plan active for unchecked live verification. Native and web plugin records refreshed. Guardrails 14/14 with a temporary index including new sources, 93/94 App fields. Final desktop builds with and without stories, session-view examples, split wasm32 and diff whitespace checks passed. PowerShell and Bun unavailable. Used direct Cargo web checks and Node for the clock check. Scoped Clippy failed on existing diagnostics. Two new ownership diagnostics fixed before sweep. No automated tests per AGENTS.md.
- Sweep — Phase 1 fixed 8 major and 2 minor findings. Phase 2 fixed 3 major findings on sparse projection, tall row jumps and split cursor preference. Snapshots 9a05b0e9, 9a307faa and 0fbc3625. Guardrails passed 14/14 after final edits. Remaining work is live verification.
- Manual checks — In the live desktop fixture, checked old and new comments on replacement line 3 in unified and split views, selecting either card, comments-only arrows, tall card navigation, scroll then k, cursor side after an unpaired deletion, click vs drag, editor, Find, focus dim, light/dark and Alt+Down/back. Unplaced card had no range. Open checks include request and provider flows, refresh races, forced contrast (theme flag did not enable it), latency and memory measurements. A long card stayed inside the outline. Next revealed a later card and manual scrolling moved away. Verified the new-side cursor preference through a deletion-only row. Still check a delayed request reveal where the programmatic scroll offset changes before mount.

### Implementation notes

- Production work spans `features/review/src` (comparison, projection, position and selection), `plugins/review` (session, request and turn navigation), native `diff` and `custom_diff` hosts, line comment cards, the optional code-view row decorator, the Review story, both plugin records and README.
- Rune stays at `b91bd98`. The decorator uses keyed children of a rendered gutter. Recheck those keys and the number drag handlers when upgrading Rune.
- A 2 pt inset and an additional 20% inner shadow with 9 pt blur keep the active hunk edge visible in the clipped viewport. The outer glow retains the design values. The underlying renderer still tints saved comment rows independently of the selection.
- Select an editable card through its header. Its text keeps the edit gesture. Explicit jumps use the virtual row and selected card marker together. Passive scroll and refresh do not request another jump.
- Next verification should use an authenticated request with multiple discussions and an actual refresh. Check a moved draft, a replaced comparison and a delayed reveal without publishing. Verify forced contrast on a host that supplies the system palette.

## Solution Overview

The plugin supplies comment identity and projection. The desktop routes explicit navigation and clicks into one Review state machine. Native code resolves each target against the displayed document. Render only the selected card, visible gutter marks and visible segments of a single outline. Use existing focus ownership to dim the decoration. No per-frame plugin call, new cache or continuous animation is needed.

## Technical Details

### Selection and color contract

| Current target | Outer edge | Strong gutter stripe and matching line number |
| --- | --- | --- |
| Hunk | Cyan, 8 pt corners | Green `p.diff.add_text` for additions, red `p.diff.del_text` for deletions. Context is quiet. |
| Comment | Strong glow in the card's own header ink | Blue on the exact verified side and range, including deleted and unchanged lines. Never derive this color from the card or change kind. |
| Unplaced, general or file comment | Same card glow | None |
| File or no target | Existing file treatment | None |

For every visible old or new cell, resolve membership first. A selected comment's range wins. Remaining cells of its enclosing hunk get only a faint blue marker. Never apply the hunk's strong red or green marks at the same time. Preserve diff fills, word marks and signs. Use the design's visual specification for exact widths, shadows, forced contrast and dimming.

### State and geometry

Use a typed target such as `None | File(path) | Hunk(anchor) | Comment(id)`. Store only stable identity. Derive line ranges, side, enclosing hunk, card ink and focus when needed. Scope the target to the existing owner and comparison. Keep cold data boxed and bounded. Model any deferred reveal as an explicit state with its destination and request identity. A pure `step(&mut State, Event) -> Effects` returns scroll and invalidation requests. Callers perform I/O, focus and redraw.

Map the original patch to the displayed projection. Recompute bounds on document or layout changes. Never identify a hunk by a gap or a card by its line number. The viewer owns scrolling and selection gestures. Avoid rebuilding the patch, collecting all row rectangles or scanning all comments per visible cell.

## What Goes Where

The checklist covers repository changes and live verification. Post-completion covers only optional observations on external systems. All paths below are relative to the repository root.

## Implementation Steps

### Task 1: Represent one target per comparison

**Files:**
- Create `features/review/src/reading/selection.rs` unless the navigation work already provides the target.
- Modify `features/review/src/reading.rs` and `features/review/src/reading/projection.rs`.
- Reset the target with the comparison in `features/review/src/branch.rs`.
- Revalidate after shared hydration in `features/review/src/session/mod.rs`.
- Consult `apps/desktop/src/plugin_host/native/diff/companion.rs` for original hunk identity and refresh rules.
- Inspect the root `Cargo.toml` for the Rune revision. If an updated Rune API is necessary, modify `Cargo.toml` and `Cargo.lock` together after it lands.

- [x] Reconcile the current branch with the navigation design. Extend an existing target if present. Otherwise put the state in the existing Review workflow owned by each session or custom comparison.
- [x] Check the pinned renderer before committing to wiring. Require an optional per-side gutter and number decoration that preserves the original number drag handlers. Also check how to observe the accepted hunk destination. If the public API lacks either capability, record the exact upstream dependency, coordinate the minimal generic extension in Rune and use one approved dev revision throughout. Do not silently drop number styling or publish upstream changes as part of this plan.
- [x] Define transitions for explicit picks, file changes, reveal completion, comparison replacement, projection changes and removal. Keep text selection independent. Use current pane focus for emphasis.
- [x] Resolve a hunk against the source patch with the same extent as **Attach hunk**. Share or extract bounded matching logic at the desktop boundary. Keep app-specific descriptors out of the feature crate.
- [x] Keep a valid comment ID across reprojection. On refresh, remap a hunk only on a unique same-file match. Discard stale completions and clear missing or ambiguous targets. Suppress decoration while a target is hidden.
- [x] Build the affected crates. Check size locks, retention accounting and ownership across session, base and request changes. Record the chosen target API.

### Task 2: Separate comment selection from reveal

**Files:**
- Modify `plugins/review/local_comments.js`, `plugins/review/request_threads.js` and `plugins/review/continuous.js`.
- Modify `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs` and `apps/desktop/src/plugin_host/native/diff/continuous.rs`.
- Use private `ReviewTarget` and `PickReview` bindings in the bundled Review document hosts. Include the native target version in both view stamps and preserve passive scroll in `plugins/review/ext_requests.js`.
- Inspect `plugins/review/panel.js` for the single-file path and `plugins/review/workflow.js` for drawer jumps.
- ➕ Modify `apps/desktop/src/surfaces/review/stories.rs` to boot the bundled Review plugin in the isolated playground. A fresh profile showed an empty panel before the change.

- [x] Separate the transient request to activate a file from the picked ID. Do not clear the ID when a reveal completes or use it to force the active file on every render.
- [x] Use annotation IDs and the native target for explicit picks in all modes. Keep `focused` and `focusedDraft` compatible for other embedders. A stale render must never reselect a comment after a hunk click.
- [x] Preserve local-to-published ID remapping, draft ownership, thread disclosure and the existing arrow order. Keep automatic toolbar fallback distinct from a deliberate selection.
- [x] Use only verified displayed ranges. Keep an unplaced card selectable without coloring unrelated code. Resolve or delete a card without leaving its glow behind.
- [ ] Build and inspect local, request and draft jumps in the live app. Scroll away after a jump, then change modes. Confirm no snap back and no repeated reveal.

### Task 3: Route hunk navigation, clicks and focus

**Files:**
- Create `apps/desktop/src/plugin_host/native/diff/selection.rs`.
- Modify `apps/desktop/src/plugin_host/native/diff.rs`, `apps/desktop/src/plugin_host/native/diff/keys.rs`, `apps/desktop/src/plugin_host/native/diff/ui_view.rs` and `apps/desktop/src/plugin_host/native/custom_diff/render.rs`.
- Route request navigation in `apps/desktop/src/plugin_host/native/custom_diff/request.rs`.
- Share the displayed range through `features/review/src/reading/selection.rs`. Use the existing measured position in `features/review/src/reading/position.rs`. Update `plugins/review/request_threads.js`, `apps/desktop/src/plugin_host/native/custom_diff/retention.rs` and the optional decorator in `crates/opencode-code-view/src/diff/view.rs`.
- Modify `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs` and `apps/desktop/src/plugin_host/native/diff/versions.rs` for events and invalidation.
- Inspect `crates/opencode-code-view/src/diff/state.rs` and `crates/opencode-code-view/src/diff/overview/mod.rs` for navigation destinations.

- [x] Resolve the adjacent source hunk from the current target before scrolling. Project its first visible line and use that destination for both selection and one reveal. Without an anchor, use the viewer's accepted destination from Task 1. Never guess from a handled key or the viewport after scrolling. Preserve cursor movement, focus guards and existing key bindings.
- [x] Install the Review decoration and selection callback for both owners, even with zero comments and no `onAnnotation`. Keep it independent of optional notes and compose it with existing row decoration. Never create dummy comment actions or alter unrelated custom diffs.
- [x] Send explicit file, whole-hunk and card picks through Task 1 for both document owners. From a comment inside a hunk, step beyond that hunk. Leave passive scroll, overview scrubbing and hover alone.
- [x] Use completed clicks that did not drag or activate a child control. Preserve text selection, gutter gestures, menus, editor focus and the existing attach and viewed actions.
- [x] Reveal once below sticky headers. Consume late requests only for the current comparison and destination. Moving focus to chat dims the target. Returning restores it without scrolling.
- [x] Include the target and emphasis in affected memo versions for both the old and new paths. Avoid structural rebuilds and dormant plugin wakes.
- [ ] Build and inspect keyboard, click, scroll, drag, copy and focus behavior in a running session and a request diff. Navigate backward from a comment halfway through a hunk and again after scrolling away. Both jumps must reach the preceding hunk.

### Task 4: Paint the correct side and line colors

**Files:**
- Create `apps/desktop/src/plugin_host/native/custom_diff/annotations/selection.rs`.
- Modify `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs`.
- Inspect `crates/opencode-code-view/src/notes.rs`, `crates/opencode-code-view/src/diff/view.rs` and `crates/opencode-code-view/src/diff/view/annotations.rs`. Add only required default hook wiring.

- [x] Use the pinned row decorator and public `El` accessors to style existing keyed number cells in the code band. Expand memoized content only on affected rows. Guard against missing keys and preserve number drag handlers. Preserve existing behavior for viewers with no Review host. Do not duplicate number glyphs, vendor a renderer or fake a navigation pick with `marked_line`. That flag also changes the row fill.
- [x] Resolve each side independently. Use the color contract above, including the matching number, quiet context, and blue reference on an old-side deletion. A split replacement can carry two strong hunk colors in one row.
- [x] Restrict the stripe to the code band, including wrapped text. Keep it out of the card below. Do not overwrite text selection, syntax, Find, existing comment marks or word-level diff colors.
- [x] Build and inspect an old/new pair with matching line numbers. Select the hunk, a new-side comment and an old-side comment in turn. Compare unified and split views.

### Task 5: Draw one rounded hunk boundary

**Files:**
- Modify `apps/desktop/src/plugin_host/native/custom_diff/annotations/selection.rs` and `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs`.
- Inspect `features/review/src/reading/position.rs` for measured row bounds and `apps/desktop/src/plugin_host/native/diff/gaps.rs` for existing decorations.

- [x] Identify actual first and last rows of the source hunk. Include original context, internal unchanged runs and inline cards. Exclude expanded neighbors, gaps and unrelated headers.
- [x] Draw continuous side edges across the visible extent with top and bottom caps only at real endpoints. Use measured bounds, including card heights. Clip the halo at the viewport and sticky header. Avoid seams, overlapping shadows and layout changes.
- [x] Apply the 8 pt radius, theme cyan, active and dimmed shadow settings from the design. Suppress the outer hunk outline when a comment is current. Keep the faint marker only.
- [x] ➕ Keep a subtle inner glow where the real viewport clips the outer halo. Preserve the existing text contrast and geometry.
- [ ] Build and inspect a request diff with zero comments and no annotation callback. Confirm the full hunk glow and colored gutters. Inspect long hunks, short hunks, stacked cards, horizontal scrolling, wrapping and collapsed files. Look for false corners, clipped glow and movement on selection.

### Task 6: Match the card glow to the native header

**Files:**
- Modify `apps/desktop/src/session/composer/line_comments/card.rs` and `apps/desktop/src/session/composer/line_comments/projection.rs`.
- Modify `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs` and `apps/desktop/src/plugin_host/native/custom_diff/annotations/discussion.rs`.
- Reuse `apps/desktop/src/plugin_host/native/custom_diff/annotations/selection.rs` for the selection paint.

- [x] Use the header's resolved ink at construction time. Cover your local and published cards, agent findings, neutral provider threads, legacy drafts and file-level fallbacks. Keep shared renderers unchanged for unselected cards.
- [x] Replace the generic focus ring on the selected card with the design's stronger two-layer halo and solid edge. Avoid stacking the old draft ring underneath. Keep keyboard focus indications on child actions.
- [x] Apply a single glow by stable ID. A reply does not recolor the root. Preserve labels, action routing and comment ordering. Keep the code range blue even when the selected card is red or amber.
- [ ] Build and inspect all six card examples. Alternate two cards sharing a row, then dim and restore focus. Verify that only one glows and that measured heights stay constant.

### Task 7: Verify acceptance criteria

**Files:**
- ➕ Refresh Review's built-in plugin records in `apps/desktop/src/plugin_host/runtime/prebaked_en.json` and `apps/desktop/assets/web-plugin-records-en.json`.
- Inspect the changed files from Tasks 1–6, `apps/desktop/src/surfaces/review/stories.rs` and the local `apps/desktop/src/stories/prototypes/review_selection/interactive.rs` when available.
- Record results in this plan's execution checkpoint.

- [x] Regenerate the native and web Review records for the new plugin sources. Check for unrelated changes.
- [x] Run `scripts/guardrails.sh` and the desktop build. Check the field and file limits, shared size locks, retained memory and source citations. Run the separate repository compile checks for affected feature sets and shared web code.
- [ ] In live Review, exercise single-file, continuous and comments-only views. Check both split and unified replacements, additions, deletions, context, shared anchors and unplaced cards against the color contract.
- [ ] Verify keyboard and mouse picks, copy, Find, editors, collapse, filtering, refresh, a moved or ambiguous hunk and fast session switches. Check that unrelated sessions never inherit a target.
- [ ] Inspect light, dark and forced contrast. Scroll through a tall card. Switch tabs rapidly with Alt+Down and check for added latency, stale highlights, spinners or plugin wakes.
- [x] Record observed results and any unavailable platform or provider checks. Review upstream host diffs for minimal wiring. Leave unresolved items open.

### Task 8: [Final] Update documentation

**Files:**
- Update `docs/plans/2026-12-23-review-selection.md` and, if user-facing guidance is needed, `README.md`.

- [x] Record any approved deviations from the design, remaining verification and final touched paths.
- [x] Describe the two line-color rules and card accents in Review guidance. Exclude story-only controls from production shortcut documentation.
- [x] Compare the final wording with the running application and the design. Keep the design link valid if the files move.

## Post-Completion

Use an existing authenticated request to observe real provider metadata when available. No comment needs to be published. If a Rune extension is required, track its upstream revision before declaring the affected rendering complete.
