---
name: upstream-sync
description: Compare the OpenCode Rune fork with anomalyco/opencode-rune or sync it by rebasing the fork commits onto upstream while preserving fork behavior and linear history.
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

On the candidate branch, run `git rebase --no-rebase-merges --no-update-refs --onto "$target" "$old_base"`. This keeps the replay linear and leaves the original and backup refs in place. Preserve each fork commit’s purpose and order. Inspect every conflict resolution, including reused resolutions, in the context of the commit being replayed. Keep fork behavior in feature-owned files and adapt the smallest necessary host hook. Review both the workspace and sidecar lockfiles and the shared Rune revision.

If the old fork range contains merges, inspect their resolutions before replay. When converting an existing sync to the same target, use its accepted tree, including subsequent fork work, as the reference. For a newer target, build the reference in a disposable worktree by integrating the pinned tips with the agreed resolutions. Compare the candidate tree with that reference and fold any missing merge-only changes into the owning fork commits. For a history-only conversion, require identical tree IDs.

If the user requests reorganizing the series, save the verified candidate on a second backup before rewriting. Group fork-owned paths by feature and keep shared host edits identifiable. Compare the final tree IDs and run `git diff --no-ext-diff --exit-code "$snapshot" "$candidate"` to verify content, executable modes and symlinks survived reconstruction.

## Verify the candidate

Verify `git merge-base --is-ancestor "$target" "$candidate"` succeeds and `git rev-list --count --merges "$target..$candidate"` prints zero. Compare the old and new fork series with `git range-diff "$old_base..$fork_tip" "$target..$candidate"`. Account for dropped or combined commits, including changes already present upstream. Inspect the final diff against the target for fork logic still embedded in shared hosts.

Run [the sync check helper](scripts/rebase-exec.sh) from the integrated worktree. It can also be used as a rebase exec on independently buildable commits. Copy it to a temporary directory first if an earlier commit predates this skill.

Build and run the affected app using a fixture, story or live entry point per `AGENTS.md`. Exercise both fork and upstream paths through the changed hosts. Check the wasm build for shared desktop changes and the relevant platform packager for sidecar staging changes. Record the commands, revisions, observations and any unverified platforms. Report the candidate branch and backup before moving a shared branch or publishing at the user's request.
