### Review recent turns

For local Git chats managed by Zerune’s agent engine, **Git changes** stays the default. Open its picker and choose **Chat turns** to see this chat’s recent turns, newest first. Each row shows the prompt preview, file count and line totals. The latest turn appears even if it changed nothing.

Under each answer that changed files, click a summary such as **3 files · +40 −12** to open that turn. Both entry points pin the selection. New answers leave your place intact. Returning to **Git changes** restores the branch comparison.

Select lines on either side to attach the saved excerpt, path, side, line range and turn to a draft. Historical diffs support copying and expanding context. Persistent comments, file restoration and publishing stay outside this view.

### Capture and storage

The agent engine captures the Git worktree just before sending a prompt and again when the turn ends. Queued prompts start capture at dispatch. Steering stays in the active turn. If a stopped or failed turn left edits, Review shows them when both captures succeeded.

A worker uses a temporary Git index and private object directory. It saves compressed full-context diffs for changed text files in Zerune, then removes the temporary snapshots. The engine records turn IDs, paths, counts and capture status in SQLite. Review uses the session and turn IDs together for reads and caching.

Capture starts automatically. A project setting lets you disable capture and clear saved history. Zerune keeps up to **20 turns per chat** and **256 MiB of compressed diffs across projects**, evicting the oldest first. Temporary files and database metadata use additional space.

### Limits and failures

- Show the full worktree diff. Flag known overlapping chats. Manual edits and other processes can also contribute changes.
- Skip ignored untracked files. List binary and oversized files by name with the reason their contents are unavailable.
- Bound capture time so a slow repository can’t indefinitely delay a prompt. If capture fails, continue the chat and show **Diff unavailable**. Keep **No changes** and **Expired** distinct.
- Keep an open turn selected if its saved diff expires. Once the view closes, release the loaded copy. Clearing project history closes affected views immediately.

I’m assuming the first release covers local desktop harnesses. Remote OpenCode sessions keep their existing server behavior. I’d set capture timeouts and per-file limits from live measurements.

### Verification

Build the engine and desktop. Inspect live Codex and Claude Code sessions with pre-existing edits, queued prompts, overlapping chats and a stop mid-edit. Check that the selected diff and attached excerpt survive later edits. Reopen after restart, check eviction and clearing, and confirm the user’s staging area and Git refs stay unchanged.
