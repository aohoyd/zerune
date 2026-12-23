# Local coding agents

In a desktop **New session** draft, open the model picker and choose a model under **Codex** or **Claude Code**. Rune uses the CLI installed and signed in on this machine. Its replies and tool calls appear in the timeline. For questions that accept free text, type an answer in the question dock or choose a suggestion. Approvals and fixed-choice forms show their allowed answers. After you answer or dismiss a Codex question, it appears in the timeline. Rune omits questions marked secret and their answers from this row.

Codex can keep working while an async question is open. Your answer goes to the active turn. If the turn has already finished, your answer starts a follow-up in the same chat. Dismissing an async question sends nothing to Codex.

New local drafts start with the harness, model, and reasoning effort you last chose, even after restarting Rune. Existing drafts keep their own choices. For models with adjustable reasoning effort, hover over the model in the picker or use the effort selector in the composer. Choose **Default** to let the harness set the effort.

Rune uses the first prompt as a provisional session title. It requests a short title from an available Luna model for Codex or a Haiku model for Claude Code. If generation fails, the provisional title stays in place. Choose **Rename** in the session menu to set your own title. A rename takes precedence over a title request already in progress.

The agent picker lists the access modes supported by the selected harness. Choosing access in a draft saves the default for future drafts using that harness. When the harness supports **Plan mode**, you can toggle it independently of access. OpenCode chats use the server’s agents and permission settings.

The context indicator shows how much of this conversation’s context window is in use. **Week** shows the percentage of the signed-in CLI account’s weekly allowance remaining. **Usage unavailable** means the harness supplied no weekly figure.

For local Codex chats, **Context** shows the measured token total for the latest request and how much input Codex read from cache. Rune uses `o200k_base` to estimate category counts from the saved context since the last compaction. Open **Raw** to inspect saved text. Export is unavailable for Codex chats. If Rune can’t read the saved history, the header still shows the measured total.

While Codex or Claude Code is working, follow-up prompts appear above the composer and run in submission order. If a prompt has no text, the queue previews a quote, note or file comment when available. Counts show the remaining comments and attachments.

**Stop** interrupts the active turn and pauses the queue. Select **Send** on the first waiting prompt to resume. Pending prompts and their paused state survive a sidecar restart and reappear when the desktop reconnects.

Attach a file, an image, a selection, or a review comment to a local chat. In **Review**, select text or lines and press `c` to focus the comment field. Press `Esc` to close it. Type a comment and press `Enter` to save it locally. Press `Enter` with the field empty or `a` with the diff focused to attach the selection to your draft.

In **Files**, saving a gutter comment attaches it to your next prompt. Both views share local comments, including those on unchanged files. Choose **Discuss** to attach an existing comment with its file and line context. The comment stays open until you choose **Resolve** in either view.

Click the **Review** comment icon to show files with open comments, including unchanged files. Select **General comments** above the folders to read findings about the whole review. You can expand or collapse folders even while filtering.

The icon shows the total number of open comments. Files with open comments show their own count before the change letter. **A** means added, **D** deleted, **M** modified and **R** renamed. Unchanged files have no letter. **Chat turns** shows the same change letters without comment counts.

To refer to another chat, type `@` in the composer and select the session from the expanded results. When a local agent chat is on either end of the reference, Rune includes an excerpt of the selected conversation in the outgoing prompt. A queued prompt keeps the excerpt captured when you submitted it.

Agents can use `add_review_comment` to record a line, whole-file or general finding without adding a composer attachment. For a local review with no hosted snapshot selected, omit `review` to use the originating session. Even with Review closed, Rune can capture lines from a repository-relative path, side and one-based inclusive range. Agents can also supply the exact lines in `placement.excerpt` for local inline findings. If Rune cannot locate the lines unambiguously, the comment appears under the file with its original location and any saved excerpt.

For a hosted PR or MR, pass the selected snapshot’s exact `review` reference. Hosted findings must be general or cover lines within a single diff hunk. An explicit local reference still targets the matching local session. Rune checks supplied references and returns an ID after saving each finding. Publishing to the hosted request is a separate action.

Agents can use `open_diff` with a repository-relative path, an old or new side, and a one-based line range. Pass the review attachment’s `comparison` reference to verify its location. The result reports `exact`, `stale`, or `unavailable`.

In plan mode, proposals open in the session’s **Plan Review** tab. Click a line number in the gutter to add a note, or select text across lines and press `Enter`. Type your note and press `Enter` to save it. Each saved note appears in the composer. Click its chip to return to the note.

Use `↑` and `↓` or `k` and `j` to move through lines and notes. Press `v` and move to select a range. Press `c` to comment on the current line or selection. Use `Shift+C` for the whole plan or, with a note selected, to add a follow-up. Press `e` to edit the selected note.

In the session composer, press `Enter` or click **Send** with an empty draft and no saved notes to start implementation. If you type feedback or save any notes, sending submits them together as one revision request. Send ordinary attachments separately. A planning command can also open a saved Markdown file with the session’s `review_plan` MCP tool. Approving a saved file returns the decision to that command.

When Codex or Claude Code spawns a native subagent, select it in the **Running** popover above the composer or in the timeline to open its read-only transcript.

On the local backend, a top-level chat can delegate through Rune’s MCP tools to a child using another agent. Children share the selected checkout by default. Request an isolated worktree when the child should edit independently. The parent can read, message, or wait on its direct children. Select a delegated child in the parent’s **Running** popover to inspect its work or reply. Use the parent session’s **… → Finished work** menu to reopen a completed child or native subagent.

Call `list_models` with `{}` to see all supported local harnesses or with `{"harness":"codex"}` to check one. Each entry in `harnesses` reports whether the CLI is installed and lists its models. A `static` source means the models are fallback suggestions. Pass the entry’s `harness` and a model’s `id` as `model` to either creation tool, or omit `model` to use the CLI default.

Each `create_chat` request and each item in `create_chats.chats` requires `harness` and `prompt`. For one workspace per existing branch, pass the exact `branch` in each item. Both `branch` and `newBranch` imply `worktree: true` and conflict with `worktree: false`.

**Migrating from `workspaceName`** — Both tools reject `workspaceName`. Remove it from each request or batch item. Pass `branch` alone to reuse an exact local branch, `newBranch` to create a named branch, or `worktree: true` without either name to generate a branch from the parent’s Git `HEAD`.

| Worktree options | Checkout |
| --- | --- |
| None | Share the parent directory. |
| `{"branch":"feature/search"}` | Reuse the main or linked worktree on `feature/search`, or create a checkout of that exact local branch if it is free. |
| `{"branch":"develop","newBranch":"feature/search"}` | Create the explicitly requested branch `feature/search` from local `develop`. |
| `{"newBranch":"feature/search"}` | Create that branch from the parent checkout’s Git `HEAD`. |
| `{"worktree":true}` | Create an anonymous workspace on a generated branch from the parent’s Git `HEAD`. |

A reused worktree keeps its owner. Rune leaves its files untouched during selection and skips project setup. If that checkout has uncommitted changes, the request stops before starting a chat. With the user’s permission, retry that item with the same `branch` and `allowDirty: true`. A missing branch or multiple checkouts of the same branch require clarification.

The result includes `cwd` and `worktreeAction` (`shared`, `created` or `reused`). Created and reused worktrees also report `branch` and `dirty`. The branch name may contain slashes even when the directory name uses hyphens.

Session tabs follow their local checkout. A Git tab shows its branch. In a colocated jj checkout Rune shows the nearest local bookmark on the current change or up to five parent steps back. At a merge it searches all parents by distance. If the nearest bookmarked level has multiple bookmarks or a conflicted bookmark, or the search finds none, the tab shows the current short change ID. A tab with an unambiguous review source can show its GitHub PR or GitLab MR through `gh` or `glab`. Rune looks up the review on first observation and when the checkout label, review source, or revision changes. A provider-only change appears on the next lookup. An empty jj change can show its sole parent’s review when that parent has one published bookmark. Branch and bookmark changes trigger a filesystem update. Ordinary file edits can take 5–90 seconds to clear the parent’s review, depending on how long checking the working copy takes.

In a Git checkout, choose **New worktree** in a local session draft. The branch name follows the selected base branch. Keep that name to check out the branch in a new linked Git worktree. If the branch is already checked out, choose **Use existing worktree** to start the session there.

To create a branch from the selected base, enter a new name or clear the field to use the exact name shown as a suggestion. Changing the base preserves your custom name or the suggestion. If no base branch is available, the new branch starts at the source checkout’s Git `HEAD`. Rune derives the worktree folder name from the branch name.

In a jj checkout, **New worktree** creates a jj workspace. Enter a workspace name or leave the field blank to accept the suggestion. By default the new change shares the source working copy’s parents. Select a local bookmark to use its target as the parent instead. Rune leaves bookmarks in place, copies the source’s sparse patterns and adds a linked Git worktree only when the source is colocated. A standalone jj source stays standalone.

Rune creates the checkout and runs project setup in the background. You can draft a follow-up while you wait and send it once the session opens. If the start fails, Rune restores the first prompt alongside your follow-up.

When creating a Git worktree in a Git-only checkout, Rune reports the path of any tracked file that requires an external Git filter, such as Git LFS. If project setup fails for a worktree created from the composer, Rune keeps the checkout and reports its path. Inspect that directory before running setup again. You can choose the existing worktree to continue.

Rune stores these chats in its application data directory. On upgrade, Rune migrates older local chats to standard session IDs. Previously copied deep links containing a legacy `ses_rune_` ID expire. Open the migrated chat in Rune to copy a fresh link. **Keep running in the background** controls whether their active turns continue after quitting the desktop app.

To check Codex image delivery manually, attach a red square to the first prompt and ask Codex to identify the attached image. Wait for the reply to finish. In the same chat, attach a blue circle and ask the same question. The first reply should identify the red square and the second should identify the blue circle. This checks an initial send and a follow-up. The harness fallback for a rejected active-turn steer remains unverified.

To check journal replay manually, start a Codex or Claude Code chat and open the same session in a second window while a reply is streaming. Close and reopen its tab in one window. Both windows should show one copy of each turn and the same final status.

## Turn capture and storage

For [Chat turns](../../README.md#review-a-chat-turn), the engine automatically captures the Git worktree just before it sends a prompt and again when the turn ends. Queued prompts start capture when they run. Steering stays in the active turn. Stopped or failed turns can show edits if both captures succeed.

The comparison covers the whole worktree, including manual edits, other processes and branch switches. **Overlapping chats** flags known concurrent chats in that worktree. Capture skips ignored untracked files, symlinks and submodules. Binary files and files over 2 MiB appear by name without a text preview. **Diff unavailable** means Zerune couldn’t capture the worktree, compare the snapshots, or load or display the diff. The chat continues.

The engine uses a private Git index and object directory, then discards the temporary trees. It stores compressed diffs in the local SQLite database. These can contain the entire text of changed files on both sides, including secrets on unchanged lines.

Zerune keeps up to **20 turns per chat**, including empty and failed captures, and **256 MiB of compressed diffs across projects**. Temporary files and database overhead use additional disk space. The oldest turns expire first. **Expired** means the saved diff is gone. If a diff expires while open, you can still read it until you close the view, switch chats, disconnect from the engine or change the project’s capture setting.

**Settings → Experimental → Capture chat turn changes** defaults to on. Turning it off cancels pending captures across projects and keeps saved diffs. When you turn it back on, capture resumes on the next turn in each enabled project.

In the **Review** picker, these controls apply to all chats and linked worktrees in the project.

- **Disable capture for this project** cancels pending captures and keeps saved turns. **Enable capture for this project** resumes with the next turn.
- **Clear project history** cancels pending captures, closes affected views and permanently removes saved diffs. It leaves chat messages, attached excerpts, the capture setting and your checkout intact.

## MCP setup and shutdown

Open **Settings → Extensions → MCP → Agent integrations**. New managed Codex and Claude Code sessions default to **Prefer v2** (MCP `2026-07-28` with legacy fallback). Choose **Require v2** to reject legacy clients or **Legacy** to request the older handshake.

External registration is opt-in. Under **External clients**, select **Register** next to Codex CLI or Claude Code CLI to add `rune` for your user account. Choose **Remove** to undo that registration. Each CLI has its own database. For other trusted local clients, choose **Copy JSON** and paste the result into their MCP configuration. Those clients share the `other` database and can access the same child chats when launched in the same directory.

For a standalone stdio server, configure the client to run `zerune-engine mcp-standalone <database> <workspace> [--plan]`. Use a separate database file for each group of clients that can share chats. Supply an existing workspace directory and add `--plan` to request plan mode. Disconnecting leaves the session manager running. Run `zerune-engine shutdown <database>` to stop the manager for that database.

External and standalone clients have delegation tools only. Child turns run with supervised access. If the agent needs an answer or approval to continue, including plan approval, the turn stops with an error. Start interactive work in Rune desktop.

## Verify migration from legacy OpenCode access settings

1. In a disposable, idle OpenCode session created by an older Zerune build, use `GET /api/session/<id>` to record the permission rules. Use a session with a user rule outside the legacy block delimited by `rune.composer.access` and `rune.composer.end`.
2. Send an ordinary prompt in the current desktop app. Read the session again and confirm that the delimited block was removed and all surrounding rules retain their values and order.
3. Repeat with another disposable session that still has the legacy block, this time submitting a slash command.
4. In a disposable session, remove the closing marker and attempt a send. Repeat with only the opening marker removed. In both cases the composer should report incomplete legacy rules, and the server should retain the same permission rules.
