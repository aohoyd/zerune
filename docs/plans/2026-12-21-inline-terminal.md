# Inline terminal in the composer

> **Execution:** use `/planning:execute` to implement this plan task-by-task with fresh subagents.

**Goal:** Let users run commands with `!` in any harness, review every result and send the ones they keep in one message.

**Architecture:** Mount a workspace terminal in the composer. Capture completed commands in the terminal worker and turn them into draft quotes on return. Keep execution independent of model submission.

**Tech Stack:** Rust, Rune, Ghostty-VT, workspace PTY service, OSC 133 shell integration, OpenCode and local agent message adapters.

**Design:** [docs/plans/2026-12-21-inline-terminal-design.md](2026-12-21-inline-terminal-design.md)

**Base:** dev@9246a493d

## Overview

Typing `!` in an empty composer opens an interactive terminal on the workspace host. Enter runs a command. At the prompt, Esc brings all completed results back to the same draft. The user can expand or remove individual results and add a question. Only an explicit send or queue action shares the reviewed content.

Keep OpenCode’s direct session shell under **Run shell command**. Make the distinction visible in the command palette and add menu. Preserve existing command IDs and bindings where they still apply.

## Context (from discovery)

- `apps/desktop/src/shell/view/composer.rs` detects a lone `!` outside IME preedit. `shell/menus/add_menu.rs` currently enters shell mode and submits `Write::Shell`.
- In `apps/desktop/src/session/inbox/send.rs`, the native agent handler runs before `submit_shell`. A local harness can receive the command as prompt text. This is a source finding. Confirm it live before changing dispatch.
- `plugins/opencode.d.ts` exposes terminal creation, input and process exit. It lacks per-command output and prompt status. Native capture needs access to the VT stream.
- `features/terminal-surface/src/calls.rs` selects the server shell and optional integration. `crates/terminal/src/marks.rs` tracks prompt rows, elapsed time and exit status. These marks alone cannot reconstruct a transcript.
- `apps/desktop/src/surfaces/terminal/mod.rs` already labels terminal quotes. `apps/desktop/src/session/agents/attachments.rs` captures quotes and calls `prompt_text()` when building agent context.

## Development Approach

- **Testing approach:** Build and inspect the running app. AGENTS.md prohibits automated tests and snapshots. Use stories only for visual inspection.
- Finish one task at a time. Keep fork behavior in feature-owned modules. Limit upstream host changes to registration and calls.
- Before changing behavior, read the pinned official sources for composer input, submission and terminal selection. Cite the corresponding source in wiring comments. Document the approved `!` change as a Zerune extension.
- Keep shared trait defaults compatible. Use `StateSlots`, explicit state machines and bounded allocations. Keep files within the repository limits.
- Update the plan when scope changes. Preserve unrelated work and leave changes uncommitted unless requested.

## Testing Strategy

Build the affected crates as each layer lands. Use `scripts/dev-fast.sh` for the desktop build. Inspect command capture with a real shell and review the outgoing content with non-sensitive sample data. Inspect the shared desktop flow in a scratch profile. Defer authenticated delivery checks. Record unavailable environments separately.

## Progress Tracking

The main session maintains the checkpoint at task boundaries and on pause. Mark completed items immediately. Prefix new work with ➕ and blockers with ⚠️.

## Execution checkpoint

- Plan: `docs/plans/2026-12-21-inline-terminal.md`. Base: `dev@9246a493d`.
- Execution start: dev@9246a493d. Current HEAD: 9246a493d. Only the design and plan were untracked at start.
- Decisions: all harnesses, separate OpenCode direct command, all completed results removable individually, explicit send.
- Tasks 1–5 and 7 implemented. Task 6 is partial. All changes remain uncommitted. No staged files.
- Phase 1 fixed 3 critical, 8 major and 6 minor issues. This included launch and edit ownership, command boundaries, PTY shutdown, input limits and fallback accessibility.
- Phase 2 fixed 1 critical and 3 major issues. A held reference lookup now checks the draft before sending. Input rejection freezes the terminal. Bash marks the end of its prompt. Remote PTYs receive an initial resize.
- Passed `scripts/guardrails.sh` (14/14, 93 App fields), `git diff --check`, the native dev-fast build with `knobs,stories`, session-view example compilation and the split wasm32 Cargo check with Rust 1.99.1. The split web build reports inline terminals unavailable.
- After gating the local activity story and its registration, both `knobs` and `knobs,stories` dev-fast builds passed. Strict Clippy still reports diagnostics in `features/terminal-surface/src/persist/mod.rs` and `features/terminal-surface/src/lib.rs`. PowerShell and Bun were unavailable for the web wrapper and clock check.
- Live checks used an isolated macOS profile and a disposable project. Fish produced separate removable results, including duplicates and a failed command. Expanded a long result, returned with Esc, tried Esc while a command ran, switched drafts with Alt+Down, and checked shell exit and a missing shell. Bash retained a command typed during another command. The sh fallback opened an editable transcript. Inspected zsh hooks separately. The headless desktop footprint was 38.4 MB with a 40.5 MB peak in one run.
- Closed the isolated app and service and removed the temporary profile. No model messages were sent. No automated tests ran.
- Cleanup moved inline launch scripts into `features/terminal-surface/src/calls/inline/`, worker I/O into `crates/terminal/src/local/stream.rs`, queue card handling into `features/inbox/src/queue/comments.rs` and menu policy into `inline_terminal/actions.rs`. Ordinary terminal integration and prompt mark files match the pinned upstream tree.
- The capture parser now ignores shell redraws without command-start marks and whitespace-only commands. In isolated fish, empty Enter returned no card, `la` plus empty and whitespace-only submissions returned one card, and `true` produced its own result. Bash and zsh kept the command after empty Enter. Rebuilt both desktop configurations and checked the split browser build and all 14 guardrails. No model messages were sent.
- Remaining checks include authenticated delivery, queue and retry behavior, direct OpenCode session shell, remote disconnection, worktree and Windows behavior, and full preview fidelity. Keep the plan active. Resume at Task 6 within the authorized scope.

## Solution Overview

The desktop composer owns focus and the draft. For native local workspaces, use a dedicated portable-pty worker so drafts and agent sessions need no OpenCode session ID. For remote sessions use the workspace server with an isolated terminal ID and filter owned IDs from tab restoration. Preserve the lazy web boundary. If the host cannot provide a PTY, report that limitation. The terminal service owns one interactive shell for each open inline terminal. The worker produces bounded plain text. The composer freezes the reviewed text into quotes. Each backend uses its normal message delivery path. No new agent-engine execution operation is needed.

## Technical Details

**Ownership.** Key work by server, draft or session, and terminal generation. Resolve the actual working directory before launch. A pending worktree may have no directory yet. Never silently run on the parent checkout or client machine. Ignore stale events and close late terminal creations on their original server.

**Capture.** Use shell integration for the accepted command and output boundaries. Read rendered logical lines before scrollback eviction. Preserve indentation and unwrap soft wraps. Never reconstruct commands from keystrokes, which can include passwords. Treat control sequences and marks as untrusted display data. They cannot trigger submission or authorize actions.

**Review.** Store each result with a stable key, command, optional exit code and bounded output. Preserve empty output and failed exits. Keep the beginning and end of large results with an explicit omission marker. Use the same formatted text for preview and delivery. Respect the existing 20,000-character quote limit and check total quote capacity before inserting a batch. If a batch cannot fit, keep review open so the user can trim it. Never silently drop a command.

**Lifecycle.** Use one transition function per machine. For the composer, model closed, opening, attached and review states with only their valid data. For capture, distinguish prompt, running and unknown boundaries. Return focus, launch, cleanup and redraw as effects. Treat async replies, disconnects and shell exit as events.

## What Goes Where

Implementation steps cover repository changes, builds and live inspection. Post-completion notes cover environments unavailable during development.

## Implementation Steps

### Task 1: Capture completed commands in the terminal worker

**Files:**
- Create: `crates/terminal/src/capture.rs`
- Modify: `crates/terminal/src/lib.rs`, `crates/terminal/src/pty.rs`, `crates/terminal/src/pty_worker.rs`
- Create: `features/terminal-surface/src/calls/inline/launch.rs` and its shell hooks

- [x] Inspect the baseline `!` flow in an isolated draft. Trace backend dispatch without sending model messages.
- [x] Add opt-in capture to the VT worker. Leave ordinary tabs and prompt navigation unchanged. Use the bounded VTE parser for both shell marks and text across split reads.
- [x] Identify the accepted command after shell editing. Install inline-only fish and zsh hooks alongside bash and PowerShell, independent of optional tab mark settings. Use output-start and completion marks for the result. Preserve unknown exit status.
- [x] Exclude shell startup text, prompt decoration, input echoes and terminal escape sequences. Handle soft wrapping, carriage returns and output without a final newline. Fall back to reviewable text when segmentation is unreliable.
- [x] Set byte and result limits before buffering. Keep a bounded head and tail per result. Surface overflow explicitly and pause further capture before losing whole results. Publish immutable batches once per change and drain them on consumption.
- [x] Build the terminal and surface crates. Inspect command boundaries and exit marks in a live shell once Task 3 mounts the capture consumer.

### Task 2: Bind an inline terminal to its owning workspace

**Files:**
- Create: `apps/desktop/src/session/composer/inline_terminal/mod.rs`, `apps/desktop/src/session/composer/inline_terminal/machine.rs`
- Modify: `apps/desktop/src/session/composer/mod.rs`, `apps/desktop/src/kernel.rs`, `apps/desktop/src/surfaces/terminal/mod.rs`
- Modify: `features/terminal-surface/src/calls.rs`, `features/terminal-surface/src/lib.rs`, `features/terminal-surface/src/mount.rs`

- [x] Register the slot, command, Escape layer and polling through feature registration. Keep the state machine independent of I/O.
- [x] Add a native local adapter in `crates/terminal/src` with a target-specific dependency in `crates/terminal/Cargo.toml` and update `Cargo.lock`. For remote sessions, use the active server’s terminal service and the actual project or worktree directory. For read-only routes, missing folders or unavailable services, explain the issue and preserve the draft.
- [x] Give the inline terminal an isolated identity. Keep it out of the regular tab list, automatic tab restoration and unrelated terminal focus changes.
- [x] Keep one shell alive across commands. Park ownership on a tab switch. On return to the message, freeze the results and release the owned terminal. Clean up abandoned launches, closed drafts and disconnected sessions.
- [ ] Build the desktop app. Inspect terminal creation and cleanup alongside an existing terminal tab when the view is connected.

### Task 3: Route the composer and keyboard to the terminal

**Files:**
- Create: `apps/desktop/src/session/composer/inline_terminal/view.rs`
- Modify: `apps/desktop/src/shell/view/composer.rs`, `apps/desktop/src/shell/menus/add_menu.rs`, `apps/desktop/src/session/composer/attachments.rs`
- Modify: `apps/desktop/src/session/inbox/send.rs`, `apps/desktop/src/session/agents/mod.rs`, `features/terminal-surface/src/input.rs`
- Modify: `crates/opencode-i18n/locales/rune/en.json` and corresponding Rune locales

- [x] Intercept only the existing lone-bang transition. Preserve IME input, literal punctuation inside text and existing attachments. Restore the original input on launch failure.
- [x] Route OpenCode’s explicit **Run shell command** through the existing direct submit path. Guard menu, palette, keybinding and restored legacy shell drafts against accidental agent submission.
- [x] Mount the terminal grid inside the composer. Show the shell, directory and **Return to message** action. Keep input, paste, scrolling and resizing within the surface.
- [x] Send Enter and terminal shortcuts to the PTY. At an idle prompt, Esc returns to the composer. Enter moves immediately to an awaiting-command state. Until the next prompt, pass Esc through and disable the return action for a known running program. For unknown boundaries, provide an explicit return action and explain the fallback.
- [x] Keep submit and queue shortcuts from sending while the terminal owns focus. Restore focus to the correct draft on return.
- [ ] Build and inspect the live UI. Run two commands using a changed directory, interrupt a process and switch tabs during launch. Check the deferred capture and cleanup work from Tasks 1 and 2.

### Task 4: Review and remove individual results

**Files:**
- Create: `apps/desktop/src/session/composer/inline_terminal/review.rs`
- Modify: `apps/desktop/src/session/composer/quote/mod.rs`, `features/annotations/src/quote/cards.rs`, `features/annotations/src/quote/mod.rs`
- Modify: `crates/opencode-kit/src/quote.rs`, `crates/opencode-kit/src/quote/wire.rs` only if existing source metadata cannot carry the result

- [x] Build an ordered group of terminal quotes. Support new drafts before a session exists. Preserve unrelated quotes and their ordering.
- [x] Give each row independent expand and remove actions. Show command, line count and available exit status. Keep repeated commands distinct.
- [x] Preview the exact outgoing command and output after formatting. Preserve meaningful whitespace. Show truncation and remaining capacity before send.
- [x] When boundaries are missing, show one editable transcript and a warning. Let the user discard it. Returning from an empty terminal adds nothing.
- [ ] Build and inspect long lines, nonzero exits, empty output, duplicate commands and missing integration. Remove the middle result and inspect the remaining order.

### Task 5: Deliver the reviewed draft once across harnesses

**Files:**
- Modify where needed: `apps/desktop/src/session/inbox/send.rs`, `apps/desktop/src/session/inbox/queue/drafts.rs`, `apps/desktop/src/session/inbox/send_failed/mod.rs`
- Modify where needed: `apps/desktop/src/session/agents/attachments.rs`, `apps/desktop/src/session/composer/inline_terminal/mod.rs`
- Modify: `features/terminal-surface/src/memory.rs`, `apps/desktop/src/shell/perf/breakdown/stores.rs`

- [x] Follow the existing quote path through OpenCode request construction and local agent context. Reuse existing serialization wherever possible. Keep terminal content labeled as user-provided output.
- [x] Permit a result-only message and a question with results. Honor existing send, queue and steer rules. Exclude removed rows from every representation.
- [x] Freeze the text on submit. On failure or retry, restore the matching draft without running commands again or overwriting newer edits. Keep promotion from draft to session and parked drafts consistent.
- [x] Account for retained bytes and release consumed captures. Bound parked resources during use and at rest. Avoid copying terminal history into each frame or waking dormant plugins.
- [x] Build and trace the queue and failed-delivery paths. Defer live delivery and retry checks.

### Task 6: Verify acceptance criteria

**Files:**
- Update: `docs/plans/2026-12-21-inline-terminal.md` with observed results and outstanding checks

- [ ] Use isolated profiles and harmless local commands only. Do not send model messages. Defer delivery checks requiring real accounts. Run `scripts/guardrails.sh` and the applicable compile checks from AGENTS.md. Check file limits, App fields, size locks, locale coverage and native and web builds.
- [x] In a disposable draft, run two harmless commands. Return with Esc. Expand one result, remove the other and type a question. Leave it unsent.
- [ ] Repeat with both results retained, a failed command and output longer than the quote limit. Check order, exit status, truncation and preview fidelity.
- [ ] Inspect a fresh draft, an existing worktree, missing terminal service, unsupported integration, shell exit, disconnection and tab switching. Verify no capture crosses workspace boundaries.
- [ ] Verify OpenCode’s direct command still creates its shell timeline entry. Check ordinary terminal tabs, rapid Alt+Down switches, idle cleanup and private memory. Record checks that could not run.

### Task 7: [Final] Update documentation

**Files:**
- Modify: `README.md`, `docs/memory-and-performance.md` if capture adds a retained memory budget
- Update: `docs/plans/2026-12-21-inline-terminal.md`

- [x] Document `!`, Enter, Esc, explicit send, removing results and OpenCode’s direct command. Explain where commands run and when output reaches the model.
- [x] Document capture limits, the editable fallback and how to review sensitive output before sharing.
- [x] Compare instructions with the live UI. Review host changes for minimal wiring and record remaining platform gaps in the checkpoint.

## Post-Completion

Do not send model messages during this walkthrough. Only with separate permission, send a question with one retained result in OpenCode, Codex and Claude. Verify that only the reviewed text arrives, that there is no earlier model turn and that queue edits and retries preserve the result without rerunning the shell.

If a platform, remote workspace or authenticated harness was unavailable, repeat the corresponding live checks there before claiming support. Record the shell and integration settings for any fallback behavior.
