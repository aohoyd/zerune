# Selection composer

> **Execution:** use `/planning:execute` to implement this plan task-by-task with fresh subagents.

**Goal:** Replace the floating selection button in chat, terminal, files and reviews with a compact field that sends or collects the selection with an optional comment.

**Architecture:** Share the row through `opencode-ui::compact_comment`. Keep session ownership, draft transitions and delivery in annotations and its desktop host. Let each surface measure the source and supply the selected text and metadata.

**Tech Stack:** Rust, Rune, opencode-ui, opencode-feature-annotations, terminal-surface, desktop composer and inbox.

**Design:** [docs/plans/2026-12-21-selection-composer-design.md](2026-12-21-selection-composer-design.md)

**Base:** dev@06daccb15

## Overview

The user can act on a selection without opening a second editor. A settled selection offers an unfocused field. Blank submissions attach the selection to the main message. With a comment, the arrow or Cmd/Ctrl+Enter sends separately. Option/Alt-click and Enter always add to the main message. Keep Copy, terminal typing and existing comment shortcuts available.

## Context (from discovery)

- This plan depends on uncommitted changes to the selection toolbars and anchors. HEAD alone lacks that baseline. Compare the working tree before editing. Preserve unrelated work, including agent-engine and plugin edits.
- `features/annotations/src/quote/bar.rs` measures visible text, the optional header and the composer dock. The current editor operates on a quote already in the main message. Opening that editor for every selection would add unwanted quotes.
- `features/annotations/src/line_comments/selection.rs` settles a released selection after 150 ms. Its offer carries a range. A range alone cannot recover the exact characters after a file changes.
- `features/terminal-surface/src/grid/pointer.rs` draws a separate button. Terminal output can invalidate the anchor. Feature crates cannot depend on one another.
- `apps/desktop/src/session/inbox/send.rs` isolates a single pending item through `send_comment`. Quotes use alternate delivery. File and review comments use default delivery. Preserve local-agent dispatch and session ownership.
- Check upstream `packages/desktop/features/annotations/src/quote/editor.rs`, `packages/app/src/composer/quote-comment-machine.ts` and `packages/ui/src/data-display/line-comment/machine.ts` before editing. Cite the applicable source at each wiring point. Keep the approved selection changes separate from saved-comment editors.

## Development Approach

- **Testing approach** — Build and inspect the live app with stories or fixtures. AGENTS.md forbids writing or running tests. Use the same approach after each task that changes behavior.
- Finish each task before starting the next. Keep fork policy in new modules and host changes to short calls. Preserve trait defaults, persisted keys and plugin contracts.
- Update the plan if scope changes. Keep files within the 800-line limit and avoid new App fields.

## Testing Strategy

Use `scripts/dev-fast.sh` and launch the resulting app with a story or `--fixture`. Inspect the visible behavior directly. Use a disposable session for live delivery with authorized access. Record which surfaces and delivery modes were available. Run repository guardrails separately.

## Progress Tracking

The main session checks off completed items, marks additions with ➕ and blockers with ⚠️, and updates the checkpoint at every task boundary or pause.

## Execution checkpoint

- Plan — `docs/plans/2026-12-21-selection-composer.md`. Base, start and current HEAD — `dev@06daccb15`.
- Preserve the unstaged agent-engine, desktop, code view, session-view, annotations, terminal, review, plugin and guardrail edits and untracked sources including `line_comments/external.rs`. Nothing staged at start.
- User approved the design and execution with subagents. No tests or commits.
- Tasks 1–6 implemented. Task 7 partially verified. README updated in Task 8. Keep the plan and design active until remaining verification is complete.
- Review added raw selection capture, independent overlay registration and receipt routing. Sweep phase 1 fixed 1 critical, 6 major and 6 minor findings. Phase 2 fixed 2 major findings. No outstanding code findings from those reviews. Verification gaps remain below.
- New draft admission stops at 32 drafts or 4 MiB per window. Existing drafts can grow beyond that threshold. Empty line-number selections keep the previous gutter workflow.
- Next action — verify real delivery in an authorized disposable environment. Keep unrelated Clippy errors separate.

## Solution Overview

Keep the empty offer separate from the main draft. Reuse the surface’s release timer and measured bounds. On first interaction, capture the source before focus can clear the highlight. Direct clicks must work without focusing the field first. Add transfers exactly one item to the main message. Send dispatches exactly one item and preserves the main message.

## Technical Details

| Input | Effect |
|---|---|
| Selection settles | Show the row without moving focus or creating a pending attachment. |
| Field click or comment shortcut | Capture the selection, retain its visual highlight and focus the field. |
| Primary button or Cmd/Ctrl+Enter | Attach a quote when the field is blank or whitespace only. Otherwise send with the surface’s delivery policy. |
| Option/Alt held | Show + in the same button bounds. Read the actual modifier on click. |
| Option/Alt-click or Enter | Add the selection and optional comment once to the main message. |
| Shift+Enter or mention navigation | Let the field handle the key before any submit action. |
| Outside click or Escape | Dismiss an empty offer. Keep typed work until explicit discard, Add or successful Send. |
| Send completion | Close on acceptance or outbox ownership. Keep the original payload and show Retry on failure. |

Use the existing reveal machines up to their shown state. Give the active interaction one explicit `State` with `Idle`, `Editing`, `Sending` and `Failed` variants. Route events through `step(&mut State, Event) -> Effects`. A direct action can leave Idle with a captured payload. Keep only the sending attempt in Sending and failure details in Failed. The caller handles focus, I/O, timers and redrawing. Keep immutable source data with the draft, including session, server, source identity, selected text, and relevant path, range and diff side. Reuse existing size limits and reject truncated selections visibly.

## What Goes Where

The tasks cover repository changes and live inspection. External dependencies and any unavailable checks belong in the handoff.

Use the paths below as starting points. Add minimal module declarations, adapters, state accounting and callbacks where required. Keep new policy in feature-owned files. The main session handles live inspection with a stories-enabled dev-fast build.

## Implementation Steps

### Task 1: Separate temporary selection drafts from attached comments

**Files:**
- Create `features/annotations/src/selection_composer.rs`
- Modify `features/annotations/src/lib.rs`, `features/annotations/src/quote/mod.rs` and `features/annotations/src/line_comments/selection.rs`

- [x] Scope the editor to the displayed server and session. Plan for independent overlay, Escape and poll registration in `apps/desktop/src/session/composer/line_comments.rs` in Task 4.
- [x] Define events and effects for the transitions above. Keep the draft in existing feature state or a StateSlot. Box cold payloads and account for retained text.
- [x] Capture the original source on activation. Never retarget a populated field on a second drag, tab switch, server change or terminal redraw. Restore it only for its owner.
- [x] Keep an explicit discard action available for typed work, for example through a compact confirmation on Escape. Let mention dismissal run first.
- [x] Build and inspect existing selection reveal, dismissal and draft isolation before switching the renderers.

### Task 2: Build the shared row and placement behavior

**Files:**
- Create `crates/opencode-ui/src/compact_comment/selection.rs`
- Modify `crates/opencode-ui/src/compact_comment.rs` and `crates/opencode-i18n/locales/rune/en.json`

- [x] Expose an opt-in row with an unfocused field and a fixed action target. Use the composer fill, raised shadow, existing arrow and Add a comment… placeholder. Keep current saved editors unchanged.
- [x] Accept measured pane and selection bounds. Start at 320 pt, clamp to pane width and grow away from the highlight. Bound long input with internal scrolling. Keep the action reachable.
- [x] Pin an active editor to the nearest pane edge when its source leaves view. Show one clipped line from the captured text. Remove it when the same source returns. Hide idle offers that scroll away.
- [x] Localize tooltips and accessible names for Send selection, Add to message, Queue, Steer, Retry and discard. Reuse existing translations and platform key labels. Show Add to message for a valid selection without a comment.
- [x] Build the desktop app. Inspect the row in Task 4 when its first caller is connected.

### Task 3: Route Add, Send and Retry without touching unrelated work

**Files:**
- Create `apps/desktop/src/session/composer/quote/selection.rs`
- Modify `apps/desktop/src/session/composer/quote/mod.rs`, `features/annotations/src/selection_composer.rs` and `features/annotations/src/quote/host.rs`
- Inspect `apps/desktop/src/session/inbox/send.rs` and `features/annotations/src/quote/editor.rs`

- [x] Adapt the captured payload to the existing pending-item format only on action. Add appends once. For Send, use a unique key and the existing isolated send path. Keep temporary entries out of persisted drafts.
- [x] Derive the visible action and dispatch mode from the same session policy. Preserve unavailable-session, upload and size restrictions. Never fall back to sending the entire draft.
- [x] Route receipts in `apps/desktop/src/session/inbox/send_failed/mod.rs` before the saved-editor guard. Include submit and disconnect in `apps/desktop/src/session/agents/mod.rs`. Local busy sends queue. Remove the temporary key on every outcome and give Retry or the outbox sole ownership.
- [x] Match async results by owner and attempt. Prevent duplicate submits while sending. On failure retain one editable payload, remove any duplicate temporary attachment and let Retry reuse the original selection.
- [ ] Build and inspect existing attached-comment delivery and main-message preservation. Leave existing editor semantics intact.

### Task 4: Connect chat and rendered Markdown

**Files:**
- Modify `features/annotations/src/quote/bar.rs`, `features/annotations/src/quote/editor/layout.rs`, `features/annotations/src/quote/machine.rs` and `features/annotations/src/selection_composer.rs`

- [x] Replace the selection button with the shared row. Retain the settled offer, drag direction, measured header and dock bounds. Reuse the existing anchor when editing begins.
- [x] Register the active overlay independently of live offers in AnnotationsFeature. Reuse home_modifiers. Route existing comment activation to the field where available. Preserve context.addSelection and avoid inventing a shortcut. Keep native selection and focus on reveal. Distinguish the pointer action from Enter, including when the modifier changes without moving the pointer.
- [x] Reuse field editing, IME handling, file mentions and newline behavior. Preserve card editing and context-menu quoting.
- [ ] Build and inspect short, backward and multiline selections, first-message placement, Copy, scrolling out and back, streaming, failure recovery and both actions with a populated main message.

### Task 5: Connect terminal selections

**Files:**
- Modify `features/terminal-surface/src/grid/pointer.rs`, `features/terminal-surface/src/grid/quote.rs`, `features/terminal-surface/src/grid/mod.rs` and `apps/desktop/src/surfaces/terminal/mod.rs`

- [x] Add a compatible hook in `features/terminal-surface/src/host.rs`. Keep the field outside the cached canvas and bind it to the original workspace and tab. Replace the terminal button shell with the shared row through the existing terminal host. Keep terminal-specific grid measurement and both selection endpoints.
- [x] Capture the selected cells before the field takes focus. When output or resize invalidates the source, retain the original text and use the pinned excerpt. Avoid redrawing the entire terminal on hover.
- [ ] Build and inspect Copy, typing at the shell, field focus, reverse selections, redraw during editing and quote-only delivery. Confirm the sent text matches the original cells.

### Task 6: Connect file and review selections

**Files:**
- Modify `features/annotations/src/line_comments/selection.rs`, `features/annotations/src/line_comments/editor.rs`, `features/annotations/src/line_comments/host.rs` and `apps/desktop/src/session/composer/line_comments.rs`
- Inspect `apps/desktop/src/session/composer/line_comments/external.rs` and `apps/desktop/src/session/composer/line_comments/review_send.rs`

- [x] Forward raw text, marks and truncation in `crates/opencode-code-view/src/notes.rs` and `crates/opencode-code-view/src/diff/view.rs` through compatible hooks and `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs`. Capture exact selected characters alongside the file range and diff side before the native selection clears. Preserve line-number selection and existing saved-comment editing.
- [x] With text, use the existing file or review comment payload and delivery route. Without text, attach a source-aware quote to the main message. Avoid blank line comments.
- [x] Trace plugin-backed file and review callers. Adapt eligible selections at the owning boundary. Keep plan-specific and unrelated plugin actions intact. Never redirect a review comment to an external publishing action.
- [ ] Build and inspect standalone files, unified reviews and both sides of split diffs. Compare partial-line, multiline and gutter selections with the resulting message or attachment.

### Task 7: Verify acceptance criteria

**Files:**
- Inspect all changed files and update `docs/plans/2026-12-21-selection-composer.md`

- [x] Run `scripts/guardrails.sh`, `scripts/clippy.sh`, `cargo check -p session-view --examples` and `pwsh scripts/web.ps1 -Check`. Record unavailable toolchains. Check size locks, locale keys, cursor allowlist and feature boundaries.
- [ ] Build with `scripts/dev-fast.sh`. In the live app repeat the interaction table across chat, terminal, files and reviews. Inspect light and dark themes, narrow panes, zoom and wrapped text.
- [ ] Inspect delivery while idle and busy, including Queue and Steer, with unrelated text, attachments and comments already present. Check acceptance, unavailable delivery, Retry and session switches during a send.
- [ ] Check rapid Alt+Down switches, idle CPU and private memory. Confirm selection changes do not wake dormant plugin VMs or introduce unbounded retained drafts. Review upstream host diffs for minimal wiring.
- [x] Record what was observed and what remains unverified. Keep the plan active for unfinished work.

### Task 8: Update documentation

**Files:**
- Update `docs/plans/2026-12-21-selection-composer.md`
- Inspect `README.md` and `CLAUDE.md` for conflicting instructions

- [x] Update existing shortcut documentation if it describes the replaced button. Keep the approved design as the decision record.
- [ ] Record final scope, manual observations, remaining checks and changed paths. Archive the completed plan and linked design together only after execution is complete.

## Execution results

- The stories-enabled dev-fast build passed. Used `OPENCODE_RUNE_BUNDLE_I18N=1 cargo build --profile dev-fast -p opencode-desktop --no-default-features --features knobs,stories` because `scripts/dev-fast.sh` omits stories.
- All 14 guardrails passed with the new files included. The session-view examples compiled. PowerShell was unavailable. The pinned Rust toolchain compiled the wasm32 browser library with the web script’s flags, and a temporary Bun install ran `scripts/web-clock.ts` successfully.
- ⚠️ Workspace Clippy passed 2 configurations and failed 7. Remaining errors include pre-existing story registrations without the stories feature, unused imports, and diagnostics in net-trust and browser-policy. No outstanding Clippy errors identified on the new lines.
- Live chat checks covered an unfocused offer, focus on click, Shift+Enter, mention insertion, Escape with empty and typed input, discard, Enter, Option-click including early modifier release, Cmd+Enter, and pinning with an excerpt on scroll. The fixture preserved the unrelated main message and previous attachment. No real messages were sent.
- After the blank-comment change, clicking + and pressing Cmd+Enter with spaces attached quotes in Timeline/Selection. In Timeline/Working, typing switched Add to message to Queue. Clearing the field restored Add to message, and Cmd+Enter attached the quote.
- Terminal checks covered forward and reverse selection, focus, typing, Enter, Option and arrow dismissal. Checked standalone file Add across resize, unified review Add and partial selections on both sides of split review. Verified independent drafts across two tabs, light and dark appearance, and the busy Queue label. Closed the isolated windows.
- macOS physical footprint in the isolated chat story was 104.3 MB closed and 119.4 MB with a draft at rest. The full debug fixture with eager plugins measured 369.8 MB, above target. These readings do not establish production overhead.
- Remaining live checks include real acceptance, Queue and Steer delivery, rejection, disconnect, Retry, local agents, cross-window results, terminal Copy and output changes, Markdown, mixed-side edits, gutter behavior, zoom, exact tab latency and dormant plugin activity. No tests were run per AGENTS.md.

<details>
<summary>Implementation and README paths relative to the starting working tree</summary>

- `README.md`
- `apps/desktop/src/dialogs/connect/mod.rs`
- `apps/desktop/src/plugin_host/native/custom_diff/annotations.rs`
- `apps/desktop/src/session/agents/attachments.rs`
- `apps/desktop/src/session/agents/mod.rs`
- `apps/desktop/src/session/composer/line_comments.rs`
- `apps/desktop/src/session/composer/line_comments/local.rs`
- `apps/desktop/src/session/composer/line_comments/projection.rs`
- `apps/desktop/src/session/composer/quote/mod.rs`
- `apps/desktop/src/session/composer/quote/selection.rs`
- `apps/desktop/src/session/events/incoming.rs`
- `apps/desktop/src/session/inbox/send.rs`
- `apps/desktop/src/session/inbox/send_failed/mod.rs`
- `apps/desktop/src/session/menu/delete_tabs.rs`
- `apps/desktop/src/surfaces/terminal/mod.rs`
- `apps/desktop/src/surfaces/terminal/selection.rs`
- `crates/opencode-code-view/src/diff/view.rs`
- `crates/opencode-code-view/src/notes.rs`
- `crates/opencode-i18n/locales/rune/en.json`
- `crates/opencode-ui/src/compact_comment.rs`
- `crates/opencode-ui/src/compact_comment/selection.rs`
- `features/annotations/src/lib.rs`
- `features/annotations/src/line_comments/cards.rs`
- `features/annotations/src/line_comments/host.rs`
- `features/annotations/src/line_comments/mod.rs`
- `features/annotations/src/line_comments/selection.rs`
- `features/annotations/src/line_comments/selection/composer.rs`
- `features/annotations/src/quote/bar.rs`
- `features/annotations/src/quote/host.rs`
- `features/annotations/src/quote/mod.rs`
- `features/annotations/src/selection_composer.rs`
- `features/annotations/src/selection_composer/editor.rs`
- `features/inbox/src/send_failed/mod.rs`
- `features/inbox/src/send_failed/outbox.rs`
- `features/inbox/src/send_failed/outbox/restore.rs`
- `features/review/src/mobile/flat.rs`
- `features/terminal-surface/src/grid/mod.rs`
- `features/terminal-surface/src/grid/pointer.rs`
- `features/terminal-surface/src/grid/quote.rs`
- `features/terminal-surface/src/grid/shell.rs`
- `features/terminal-surface/src/host.rs`
- `features/terminal-surface/src/input.rs`
- `features/terminal-surface/src/menu.rs`
- `features/terminal-surface/src/side_ops.rs`

</details>

## Post-Completion

Live queue, steer and failure recovery require a suitable session and backend. Report any paths that could not be exercised, including platform-specific shortcuts. No external publication or configuration change is planned.
