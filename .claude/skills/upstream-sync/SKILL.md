---
name: upstream-sync
description: Compare or sync the OpenCode Rune fork with anomalyco/opencode-rune, review behavioral collisions, and port upstream changes while preserving fork functionality.
---

# Upstream sync

Read the root `AGENTS.md` for the fork inventory, crate boundaries, official behavior reference and build checks.

## Pin the inputs

Record the current branch, tip, dirty and untracked paths, and `git worktree list`. Check `git remote -v` before selecting upstream. When fetching official dev directly, use `git fetch --no-tags https://github.com/anomalyco/opencode-rune.git dev` and immediately resolve `FETCH_HEAD` to a full SHA. Use the requested target for a port to another revision. Record the merge base with the fork tip and inspect the graph if it differs from the last recorded upstream base.

## Review both sides

1. Compare the old base to each tip with `git diff --no-ext-diff --stat` and inspect the affected callers. Use [the discovery guide](references/discovery.md) for semantic changes that Git can merge cleanly.
2. Run `git merge-tree --write-tree "$fork_tip" "$target"` to preview textual conflicts between the pinned commits. Account for working-tree changes separately. For a comparison request, report findings here.
3. For each unresolved user-visible choice, describe the affected action and what each implementation preserves. Record the user's decision before changing that behavior. Continue independent work while waiting.

## Integrate in a separate worktree

Preserve the original tip on a named local backup. If relevant edits are uncommitted, include them in a checkpoint with the user's authorization or copy them into the candidate and verify the copy. Create a separate branch and worktree from the input. Preserve existing WIP checkpoints.

Use the requested integration method. For a merge, merge the pinned target into the candidate. For a linear replay, use `git rebase --onto "$target" "$old_base"` on the candidate. Inspect the staged result of each conflict resolution, including reused resolutions. Keep fork policy in its owning module and adapt its calls to the new host. Review workspace and standalone sidecar lockfiles and the shared Rune revision.

When replaying a fork that previously merged upstream, merge the pinned target into a separate copy of the original fork tip and resolve it using the agreed behavior. Use this integration as the reference tree. A rebase can omit changes recorded only in merge commits. Compare the replay to the reference with `git diff --no-ext-diff "$reference" "$candidate"`, port missing resolutions into their owning commits, and account for every remaining difference before moving the fork branch.

If the user requests reorganizing the series, save the verified candidate on a second backup before rewriting. Group fork-owned paths by feature and keep shared host edits identifiable. Compare the final tree IDs and run `git diff --no-ext-diff --exit-code "$snapshot" "$candidate"` to verify content, executable modes and symlinks survived reconstruction.

## Verify the candidate

Run [the sync check helper](scripts/rebase-exec.sh) from the integrated worktree. It can also be used as a rebase exec on independently buildable commits. Copy it to a temporary directory first if an earlier commit predates this skill.

Build and run the affected app using a fixture, story or live entry point per `AGENTS.md`. Exercise both fork and upstream paths through the changed hosts. Check the wasm build for shared desktop changes and the relevant platform packager for sidecar staging changes. Record the commands, revisions, observations and any unverified platforms. Report the candidate branch and backup before moving a shared branch or publishing at the user's request.
