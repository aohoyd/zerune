# Projects in the upstream Sessions sidebar

> **Execution:** Implemented. Interactive checks remain open in Task 6.

**Goal:** Use the upstream Sessions list for Projects while retaining Zerune’s project trees, session details and actions.

**Architecture:** Sessions owns the ordered rows, viewport, keyboard navigation and drag targets. Zerune modules supply project rules and row content through small host calls. Retire the separate renderer after live verification.

**Tech Stack:** Rust, Rune virtual rows, desktop navigation, opencode-feature-settings.

**Design:** none

**Base:** dev@6aef7f444

## Overview

The user approved the design in chat. The existing Projects entry and Sessions grouped by project should lead to the same list. Keep the current behavior of other groupings, manual side tabs and narrow navigation. Preserve saved layouts and session ownership.

## Context (from discovery)

Paths beginning with `shell/`, `session/` or `workspace/` below are relative to `apps/desktop/src/`.

- Desktop `6f1e8a34` corresponds to OpenCode `d310de2c`. Review the pinned `packages/app/src/shell/navigation/` sources before changing visible behavior. Cite the relevant files at integration points.
- `shell/tabs/actions.rs` currently routes Projects to a separate surface and visible order. `shell/navigation/view_model.rs` already groups by project, separates pins and assigns running roots before custom sections.
- `features/settings/src/new_navigation.rs` forces subagents and the running tray off on load. The active row layout also differs from the legacy custom layout. The approved behavior requires settings work.
- `shell/view/sidebar/project_panel/` owns tree rules and badges. The tab strip reuses its badge code. Branch watches and startup candidates depend on its checkout directories.
- Recheck the dirty tree before work. Preserve existing agent, review, plugin and other edits. Use fff for all repository searches.

## Development Approach

Complete tasks in order. Keep each change buildable. Use native Rust because the extension needs the same visible order and geometry as keyboard and drag handling. Keep policy in feature-owned files. Use StateSlots for new transient state and explicit state/event transitions for disclosure changes. Preserve existing storage keys and enum representations.

## Testing Strategy

AGENTS.md prohibits automated tests. Build with `scripts/dev-fast.sh` after code changes. Inspect the running app with a fixture, story or live session. Record what was actually observed and any unavailable checks.

## Progress Tracking

Mark completed items with [x]. Record new work with ➕ and blockers with ⚠️. Update the checkpoint at task boundaries or pauses. Revise this plan if scope changes.

## Execution checkpoint

- Execution started on `dev@6aef7f444`.
- Follow-up changes restored Pull requests below Automations and added independent archiving for editable subchats. The project-subchat-archive fixture shows Archive on the idle chat and Unarchive on its archived sibling.
- Tasks 1–5 implemented. The old panel renderer and duplicate branch scanner are gone. Shared artwork and the Projects fixture remain. Task 7 updated README.md. ARCHITECTURE.md needs no change to crate ownership.
- Task 6 is partial. Desktop built with the dev-fast profile and knobs,stories. All 14 guardrails passed. The session-view examples and direct wasm32 opencode-web check passed. The scoped desktop Clippy run with perf-monitor completed with warnings.
- ⚠️ Workspace Clippy reported failures across seven configurations including existing net-trust, browser-policy and office-engine diagnostics. The knobs-only build lacks story types in the existing local-agent code. PowerShell and Bun are unavailable, so the web-clock script remains pending.
- Review pass 1 identified stale selection after pin-group folds, missing project row memoization and settings compatibility. Restored the legacy key, scoped the new keys and fixed selection and memoization. Also restored the perf-monitor map type and reduced navigation/mod.rs below the file limit. Pass 2 reviewed callers, builds and fixture output in this session.
- Inspected rendered UI trees for sidebar-project-panel, no-project, project-background-subchat, project-native-subchat and new-navigation-busy. Saw pins, Open Project, 47-point rows, status/time, checkout text, GitHub and GitLab badges, Show more, Archive, the selected child and 28-point rows outside Projects.
- Next action is interactive acceptance verification. Remaining work includes saved choices after restart, live remote checkouts, folds, tray changes, drag, archive/restore, keyboard repeat and memory measurements. Keep the plan active until those checks finish.

### Follow-up sweep

Phase 1 identified five major issues in archive eligibility, closed projects, pin visibility, custom layout geometry and keyboard focus. Phase 2 found three more major issues in overflow selection, empty child disclosures and folded pin groups. Applied fixes for all eight in session.

The desktop build with stories, direct wasm32 check and 14 guardrails passed. Scoped desktop Clippy with perf-monitor completed with warnings. Inspected sidebar-project-panel, project-background-subchat, project-native-subchat and new-navigation-busy as rendered UI trees. These inspections cover static layout only. Manual checks from Task 6, including keyboard focus after folds, saved custom layouts and archive/restore across server changes, remain open.

## Solution Overview

The list order is pins, unassigned drafts, custom sections, project trees, Hidden and Archive. The optional bottom tray takes running unpinned roots, including custom-section members. A session appears once. Its children follow it unless pinned separately. Finishing a run returns the tree to its assigned group.

## Technical Details

Resolve settings before building the cached view. Use server-scoped session identities and project keys. Apply membership and folding before deriving visible order, shortcut positions and drag geometry. Keep row metadata separate from structural changes. Use existing data sources and narrow invalidation so a badge or clock update cannot reorder the list.

## What Goes Where

The tasks cover repository changes and local verification. Post-completion covers checks that need additional environments.

## Implementation Steps

### Task 1: Resolve Projects preferences

**Files:** Modify `features/settings/src/new_navigation.rs` and `shell/navigation/customize.rs`. Create `features/settings/src/new_navigation/projects.rs`.

- [x] Define one effective Projects predicate for the existing entry and Recent grouped by project. Preserve legacy vertical migration and saved Manual preferences.
- [x] Add Projects controls for Show subagents and the running tray. Default both off. Persist explicit choices without enabling ignored legacy flags in other groupings.
- [x] Resolve a saved custom layout before applying the Projects default. Preserve settings when switching groups. Reuse localized labels and update locale coverage if needed.
- [ ] Build and inspect settings after reopening a window. Leave the old Projects rendering route intact until Task 5.

### Task 2: Build one ordered project list

**Files:** Create `shell/navigation/projects.rs` and `shell/navigation/projects/tree.rs`. Modify `shell/navigation/mod.rs`, `shell/navigation/source.rs`, `shell/navigation/view_model.rs` and `shell/navigation/subagents.rs`. Consult `shell/view/sidebar/project_panel/listing.rs` and `workspace/search/recent_page.rs`.

- [x] Reuse upstream pin order, tray precedence and custom membership. Keep a project header accessible when its last session moves to the tray.
- [x] Place unassigned drafts after pins. Put assigned drafts first in their trees. Preserve draft-only projects, Other, existing filters, project actions and server boundaries.
- [x] Preserve the five-root preview, Show more/less, folded groups, selected and active exceptions, tree guides, and reveal on descendant navigation. Keep an explicit fold until the route changes as it does today.
- [x] Load and show editable children even when Show subagents is off. Gate additional agents separately at data loading, filtering and expansion. Preserve pinned children, sibling order, active selection and requests for attention.
- [x] Include Hidden and a separate Archive with counts, archive ordering and stable row identities. Keep the shared cached list as the only source of visible order.
- [ ] Build and inspect the shared Sessions project grouping with pins, nested children and collapsed projects.

### Task 3: Render Projects rows and actions

**Files:** Create `shell/navigation/projects/row.rs` and `shell/navigation/projects/archive.rs`. Modify `shell/navigation/row.rs`, `shell/navigation/row_actions.rs` and `shell/navigation/list.rs`. Reuse `shell/view/sidebar/project_panel/{session_row,badge}.rs`.

- [x] Use upstream row measurements for normal rows, pins, nested rows and drag previews. Keep shortcut hints and inline rename behavior.
- [x] Default line one to the model provider icon, title, GitHub PR or GitLab MR badge, then status or relative time. Preserve provider fallbacks and badge states.
- [x] Put the worktree or branch glyph, branch name, path tooltip and child disclosure on line two. Omit unknown details without changing height. Truncate text before controls.
- [x] On hover or keyboard focus, replace the corner indicator with Archive only on eligible rows. Preserve editing, busy, approval and input restrictions. Keep Hide in the menu and the badge visible.
- [x] Preserve archive age, open, Restore, confirmed Delete and View all. Keep Hidden’s timed and reply-based behavior independent.
- [ ] Build and inspect narrow and wide rows, missing metadata, keyboard focus and saved layouts.

### Task 4: Connect metadata to the shared list

**Files:** Modify `session/inbox/branches/project_panel.rs`, `session/agents/startup_candidates.rs`, `shell/navigation/projects.rs` and `shell/view/tab_strip/checkout.rs`. Consult `session/inbox/model.rs`.

- [x] Replace old surface checks and checkout enumeration with the effective grouping and shared visible rows. Preserve local startup discovery and active-server boundaries.
- [x] Reuse branch and request watches. Keep I/O out of rendering. Release obsolete watches on group or server changes. Keep local-only data off remote rows.
- [x] Keep badge helpers available to side tabs. Avoid a second tree cache or a full transcript scan per frame.
- [ ] Build and inspect local and remote rows during checkout and server changes. Confirm absent data leaves usable rows.

### Task 5: Switch navigation and retire the old renderer

**Files:** Modify `shell/tabs/{actions,navigation}.rs`, `shell/view/sidebar.rs`, `shell/view/sidebar/pinned_area.rs`, `shell/view/sidebar/selection/{mod,model}.rs` and `shell/navigation/list.rs`. Retire obsolete code in `shell/view/sidebar/project_panel.rs` and its sibling directory.

- [x] Route Projects through Sessions. Resolve the current editable child correctly even with additional agents disabled. Keep narrow navigation unchanged.
- [x] Use shared viewport rows, focus stops and selection order for folds, paging, pin moves, custom-section drops, tray transitions and Archive. Preserve drag autoscroll and keyboard shortcuts.
- [ ] Build and compare both entry paths live. Check for duplicate stops, stale selection and drifting drop targets before removing the old path.
- [x] Trace all ProjectPanel callers with fff. Remove only superseded rendering and ordering code. Retain shared helpers and fixtures. Rebuild and reopen Projects.

### Task 6: Verify acceptance criteria

**Files:** Review the changed files and record results in this plan.

- [ ] Follow a pinned parent, separately pinned child and editable subchat through folds, custom sections, tray transitions and restart. Verify both options on and off.
- [ ] Inspect archive and restore, Hide until reply, draft ownership, empty groups, long branches, badge states and disconnected servers. Use disposable data for destructive actions.
- [ ] Scroll a long list, drag across the viewport and repeat Alt+Down. Check instant switches, focus, numeric shortcuts, correct row targets and no stuck spinners. Compare private memory and heap breakdown against the starting build.
- [ ] Run `scripts/guardrails.sh` and applicable compile checks from AGENTS.md. Review size locks, cache bounds, tracked reads, file limits and host diffs against the pinned base. Record any unverified platforms.

### Task 7: Update documentation

**Files:** Review `README.md` and `ARCHITECTURE.md`. Update this plan.

- [x] Correct outdated navigation or ownership guidance where needed. Document the Projects controls and distinction between Archive and Hide.
- [x] Record final verification, unresolved issues and remaining manual checks. Leave unrelated work untouched.

## Post-Completion

If local access is unavailable, record pending checks for live GitHub and GitLab badge transitions, additional servers and platform-specific memory behavior. No release or upstream sync is part of this plan.
