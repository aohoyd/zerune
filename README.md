<h1 align="center">Zerune</h1>

<p align="center">
  OpenCode Desktop, rewritten from scratch in Rust on <a href="https://github.com/anomalyco/rune">Rune</a>.<br>
  10–100× faster and lighter. Native on macOS, Windows, and Linux — and the same app in the browser over WebGPU.
</p>

<p align="center">
  <a href="https://opencode.ai"><picture><source srcset="https://opencode.ai/brand/badges/opencode-built-with-a-dark-20.svg" media="(prefers-color-scheme: dark)"><source srcset="https://opencode.ai/brand/badges/opencode-built-with-a-light-20.svg" media="(prefers-color-scheme: light)"><img src="https://opencode.ai/brand/badges/opencode-built-with-a-light-20.svg" alt="Built with OpenCode" height="20"></picture></a>
  <img src="https://img.shields.io/badge/engine-Rune-242424?style=flat-square&labelColor=161616" alt="Engine: Rune" height="20">
  <img src="https://img.shields.io/badge/backends-Metal%20%C2%B7%20DX12%20%C2%B7%20Vulkan%20%C2%B7%20WebGPU-242424?style=flat-square&labelColor=161616" alt="Backends: Metal, DX12, Vulkan, WebGPU" height="20">
</p>

<p align="center">
  <picture>
    <source srcset="docs/assets/app-hero-dark.png" media="(prefers-color-scheme: dark)">
    <source srcset="docs/assets/app-hero-light.png" media="(prefers-color-scheme: light)">
    <img src="docs/assets/app-hero-light.png" alt="Zerune session with native GPU generative UI, vector flowchart, and split diff review" width="100%">
  </picture>
</p>

## Try Zerune

[Run Zerune from source](#run-from-source) to try the local Codex and Claude harnesses and the pull request board.

Zerune is an independent fork of [OpenCode Desktop](https://github.com/anomalyco/opencode/tree/dev/packages/desktop). The desktop workspace lives at the root of this repository. Zerune builds locally. GitHub Actions and automated releases are disabled.

The [upstream sync guide](.claude/skills/upstream-sync/SKILL.md) explains how to pull desktop changes while keeping the fork commits separate.

## What's inside

<p align="center">
  <img src="docs/assets/showcase-terminal.png" alt="Side tabs, session timeline, and Ghostty-VT terminal pane" width="49%">
  <img src="docs/assets/showcase-diagram.png" alt="Native GPU vector sequence diagram in light mode" width="49%">
</p>
<p align="center">
  <img src="docs/assets/showcase-appearance.png" alt="Settings Appearance showing Windfoil GPU outline text rendering" width="49%">
  <img src="docs/assets/showcase-egg.png" alt="New-session wordmark Easter egg: 800-pin 3D GPU board and lodger" width="49%">
</p>

- **Windfoil GPU text.** Draws each glyph's exact coverage directly from its vector outline on the GPU, so text stays sharp while zooming or moving.
- **Zero Chromium at startup.** The built-in browser pane (`⌃⌘B` / `Ctrl+Alt+B`) fetches an isolated CEF sidecar (`apps/browser-engine`) lazily on demand. If you never open it, you never pay for it.
- **Maximize a panel.** Press `Shift+Esc` to maximize chat, the focused split pane or the bottom panel. Press it again or switch sessions to restore the layout. Reassign **Toggle Maximize Panel** in **Settings → Shortcuts**. Plain `Esc` keeps its usual behavior.
- **Real native engines.** **Ghostty-VT** (`libghostty-vt`) terminal tabs, virtualized syntax-highlighted code and split diffs (`opencode-code-view`), native GPU ```` ```ui ```` generative UI and vector diagrams (`rune-parts`), lazy-downloaded Word/Excel/PowerPoint previews (`apps/office-engine` + `office-protocol`), local **Hex** voice dictation (`hex-client`), crash-safe SQLite with an mmap draft journal (`opencode-storage`), and 64 locales with RTL.
- **0 ms UI iteration.** Built-in Psychoscript JS plugins (`plugins/*`) reload live in place with `--plugin-hot` without touching `rustc`.
- **Headless eyes, zero tests.** By policy, this workspace has no automated tests or mocks (*"Application code is truth"*, see [AGENTS.md](AGENTS.md)). The binary renders any scene or 111-story playground view offscreen to PNG (`--snap`), dumps its live element tree (`--tree`), and replays scripted input (`--script`).
- **Weird things built right in.** Pull on the final `e` of the wordmark on a new-session tab — something lives inside it, and pulling it out pops the letters into an 800-pin 3D GPU board and Brick Breaker with synthesized sound (`features/egg`). Press `⌘⇧⌥R` (`Dev › Rewind`) to enable Rewind recording (off by default), then press it again to freeze the last minute of layout frames and scrub a glitch frame by frame.

The desktop app also supports [local Codex and Claude Code sessions](apps/agent-engine/README.md).

In **Settings → Appearance → Theme**, **Cendre**, **Cendre Medium**, and **Cendre Soft** each keep their dark palette in both appearance modes.

### Run commands before sending a message

On desktop, type `!` in an empty composer or choose **+ → Open inline terminal** in OpenCode, Codex or Claude Code. The shell starts in your project folder or existing worktree. Remote workspaces run commands on the server and require an existing session with a terminal service. The split WebAssembly build lacks inline terminals.

Press `Enter` to run each command. Changes such as `cd` carry over until you return to the message. A running program receives `Esc`. At the shell prompt, press `Esc` to close the terminal and review the results in your draft. If Zerune can’t detect the prompt, choose **Return to message** and edit or discard the transcript.

For commands longer than 3,000 bytes, Zerune captures an editable transcript and pauses capture at the next prompt it can identify. You can edit the transcript up to 20,000 characters. The terminal queues up to 64 KiB of input, including overhead. If it skips a paste, wait or paste a smaller block.

Expand each result to check the command and output for secrets. Click **×** to remove both. Capture stops at 16 results. If several batches put you over 16, remove results before sending. For output over 16,000 characters, Zerune keeps the first and last 8,000 and marks the gap.

Add a question if you like, then send or queue the message. The model receives the results you keep together in one message when it’s sent. Running commands in the inline terminal alone sends nothing to the model.

**+ → Run shell command** requires an existing OpenCode session. Pressing `Enter` submits the command directly to that session without the draft review step.

### Organize sessions by project

Choose **Projects** or group the Recent sidebar by project. Pins appear first, followed by unassigned drafts and custom sections. Each project lists its drafts above its chats. Use **Show more** to see older chats. Select **Row layout** in List options to customize the two-line default.

Expand a parent to see editable subchats. Turn on **Subagents** to include other agents. **Running at bottom** temporarily moves running, unpinned sessions to the tray. They return to their group when they finish.

Hover over or focus an idle chat and choose **Archive**. Archiving an editable subchat leaves its parent and siblings in place. Expand **Archived** and choose **Unarchive** to return it to its parent. Read-only agents follow their parent. To put a chat aside until a reply or a time you choose, use **Hide** in its menu.

### Review branch and working-copy changes

Open **Review → Git changes**. On a local checkout, the current branch shows staged, unstaged and nonignored untracked changes. Choose a different local or remote-tracking branch to include commits since the merge base. The picker remembers your choice for each repository and branch. Remote sessions use their server’s comparison.

Click a folder to expand or collapse it, even while filtering files. The sidebar header shows total lines added and removed. Each file with open comments shows a count before its change letter. **A** means added, **D** deleted, **M** modified and **R** renamed. Unchanged files have no letter.

**Single file** previews the selected path. **Continuous** shows one scrollable diff with folding file headers, **Viewed** checkboxes and an overview rail. Use the chevrons to expand nearby lines, click the count to expand both edges, or Shift-click for the whole gap. **Hide unmodified lines** folds that gap again.

Select lines or attach a hunk to include its text in a question. **Add to review** on an assistant message saves a finding in this session.

In **Review**, select text or drag across line numbers to show the comment field. Press `c` to focus it or `Esc` to close it. Type a comment and press `Enter` to save it locally. To attach the selection to your chat draft, press `Enter` with the field empty or `a` with the diff focused.

In **Files**, drag the gutter `+` to comment on a range. Saving the comment attaches it to your next prompt. For selected text, **+** or `Cmd/Ctrl+Enter` attaches the quote when the field is empty. Type a comment to show **↑** and send it separately with the selection. `Enter` or Option/Alt-click adds it to your draft.

Local comments appear in both views. Choose **Discuss** on an existing comment or agent finding to add it to your draft. Sending the prompt or removing the card leaves the comment open.

The comment button in the **Review** header shows the number of open comments when there are any. Click it from either mode to open **Continuous** and filter the tree to files with comments, including unchanged files. Select **General comments** above the folders to read discussions that apply to the whole review.

In this view, each commented range appears with a few surrounding lines of code. Use the toolbar arrows to move to the previous or next comment, even within the same file.

#### Select a hunk or comment

Click a line inside a Git hunk to select it. Expanding nearby lines doesn’t extend the hunk. Drag to select text. With the diff focused, press `j` for the next hunk or `k` for the previous one. A cyan outline surrounds the selected hunk. Gutter stripes and line numbers are green for additions and red for deletions.

Click a comment’s header to select it. Click the text of a local comment to edit it. The selected card glows in the color of its header. Blue gutter stripes and line numbers mark the exact range on the side the comment refers to. This includes deleted or unchanged lines. If Zerune can’t locate the range, only the card glows.

In forced contrast, look for solid outlines and stripes in the text color.

Scrolling keeps your selection. Moving focus to chat dims the highlight. Returning to **Review** restores it without scrolling.

#### Review with the keyboard

On macOS, press `⌘→` to focus the visible right panel, even while typing a draft. Press `⌘←` to return to chat. If the panel is closed, `⌘→` keeps its normal text editing behavior. Use `⌃⌘R` to open Review.

In chat on macOS, press `⌘E` to open the session folder in the app selected under **Open in**. With the **Review** diff focused, `⌘E` opens the reviewed file in Zed, Zed Preview, Winc or VS Code with the session folder as the project root. If you’ve selected a line, the editor jumps to it. If the file is missing or you’ve chosen another app, only the session folder opens.

In the diff, press `?` for the current bindings. Change them under **Settings → Shortcuts → Review**. The pane focus and Viewed commands have default bindings on macOS only.

| Shortcut | Action |
| --- | --- |
| `↓` or `j`, `↑` or `k` | Visit the next or previous hunk across files, or the next or previous comment in Comments view. |
| `g`, `⇧G` | Jump to the first or last hunk or comment. |
| `[`, `]` | Visit the previous or next file. Hold Shift to skip viewed files. |
| `⇧↑`, `⇧↓` | Move one line up or down. |
| `←`, `→` | Switch sides of a split diff. |
| `v`, `Esc` | Start or finish a range with `v`. Extend it with `⇧↑` or `⇧↓`. Clear it with `Esc`. |
| `c` | Comment on the cursor line, or on an explicit mouse or `v` selection. |
| `⇧C` | Comment on the whole hunk or file. On a local comment, add a follow-up below it on the same range. On a thread that accepts replies, open Reply. |
| `a` | Attach the highlighted hunk, line or selection to the chat draft. |
| `⌃K`, `⌃⇧K` | Mark viewed and advance to the next unviewed file, or mark unviewed. When all files are viewed, focus stays put. |
| `/` | Filter files. Use the arrows to choose a result and Enter to open it. |
| `⌥C`, `⌥S`, `⌥M` | Toggle Comments, split diff or Continuous mode. |
| `⌥H`, `⌥Z`, `⌥⇧Z` | Toggle unchanged lines, fold the current file or fold all files. |
| `⌥B`, `⌥T`, `o` | Choose the base, choose the review source or open the file. |
| `d`, `r`, `e`, `x`, `p` | Discuss, reply, edit, resolve or pin the selected comment where supported. Discuss keeps focus in Review. |
| `Enter`, `⇧R` | Open comment actions or refresh remote comments. |
| `⇧P`, `⇧S` | Preview a post or open **Review & send**. Publishing requires confirmation. |

### Review a chat turn

In a local Codex or Claude Code chat in a Git worktree, open **Review**, click **Git changes** and choose **Chat turns**. Browse recent turns, newest first, including turns with **No changes**. Search matches the first 160 characters of each prompt.

The file tree uses the same collapsible folders and change letters as **Git changes**. Saved turns have no comment counts.

You can also click the file count and line totals below an answer that changed files. If the summary is hidden, enable **Settings → Preferences → Timeline → Changed files**. This setting only controls visibility. Either route pins the saved diff while new answers arrive. Choose **Git changes** in the picker to return to your previous branch comparison.

Select a line or drag across line numbers on one side of the diff, then press `a` to attach the selection to your draft. You can also click the gutter `+` to attach a line directly. Your draft keeps the saved text, path, side, line range and turn, even if the file changes or the diff expires. Reviewing a turn never restores or reverts files.

Zerune automatically saves full text for changed files, including unchanged lines that may contain secrets. The diff can include anyone’s edits. **Overlapping chats** means another chat used the same worktree during the turn.

Turn off **Settings → Experimental → Capture chat turn changes** to stop capture across all local projects. Saved diffs stay available. Turning capture back on preserves each project’s preference. To manage one project, use **Disable capture for this project** or **Clear project history** in the Review picker. See [capture and storage limits](apps/agent-engine/README.md#turn-capture-and-storage).

### Review pull and merge requests

On desktop, install and sign in with `gh` for GitHub or `glab` for GitLab. For self-managed GitLab, authenticate `glab` with the instance that hosts the repository.

#### Read discussions alongside local changes

In **Review → Git changes**, Zerune compares your branch against the target of a matching open PR or MR as soon as it finds one. If you previously chose a base for this branch, Zerune keeps that choice while the ref exists.

Remote comments load automatically when the base matches the request target. Click the PR or MR badge beside **Base** to hide or show them. Switching away from the target hides the badge and discussions.

To switch back to the request, open **Base** and choose the PR or MR under **Suggested**. Choose a remote copy of your current branch to compare against its merge base while keeping uncommitted changes visible.

Click the comment button in the **Review** header to see remote threads alongside local comments. Outdated threads stay in this list even when Zerune can’t verify their location in your checkout. Choose **Open discussion** to see the original on GitHub or GitLab.

Blue **You** marks your local comments and any published comments or replies Zerune can match to your signed-in account. Hover over **You** on a published comment to see the username. Choose **Refresh comments** to load the latest discussion.

#### Post a saved comment from the diff

Click the gutter `+` beside a line or select text, type a comment and press Enter. **Local** identifies the session copy. Click the comment text to edit it. **Discuss** adds it to the chat composer without sending or publishing it.

After you submit a comment, the card shows **Staged in GitLab** for a private GitLab draft or **Delivery unconfirmed** if the write may have succeeded. If delivery details haven’t loaded, the card can still say **Local**. Check **Review & send** before retrying.

1. Click the GitHub or GitLab logo beside **Discuss**, or choose **Post to PR** or **Post to MR** from **…**. Zerune uses the current request even when discussions are hidden or failed to load. If the base doesn’t match a request, use **… → Choose PR or MR…** first.
2. Check the request number. Hover over the blue checkmark to see the account and location. Click the checkmark to publish the saved text, or click **×** to cancel. Editing the comment or switching tabs also cancels confirmation.

If Zerune can’t match the saved lines to a unique location in both your checkout and the published diff, cancel or choose **Preview general comment**. The blue checkmark then posts to the general discussion. Anyone who can read the request can see the post.

To post an agent finding or start a general discussion, choose **Post to PR** or **Post to MR** above the diff, then select the finding or **New comment**. Use **Reply** on a supported thread. Check the text before choosing **Post comment** or **Post reply**.

Look for **Posted** on the opening comment. Expand the discussion to check replies. If the local card is still visible, choose **… → View posted comment** to open the published copy. Edits to the local draft stay private.

#### Send selected comments from this session

Choose **Review & send** beside the PR or MR badge to see open, unsent comments grouped by file. Check the account, request, revision, locations and text. All boxes start unchecked. **Select all** covers only eligible comments. Select up to 100 at a time, then choose **Submit review** when available. Unchecked comments stay private. **Cancel** returns to the diff without uploading anything.

Comments marked **Needs a new location** stay out of the review. Add a comment on the current lines or use the individual posting option to make a general comment. Findings, replies and drafts from the standalone request page have separate posting controls.

- **GitHub** groups inline comments in one review and posts each general comment separately. If you already have a pending review on GitHub, finish it there before submitting another inline review.
- **GitLab** publishes the selection as one review when Zerune can verify a stable GitLab release of 19.7 or later. Otherwise, **Stage in GitLab** uploads only the selected comments as private drafts and opens the MR. **Check all pending drafts before submitting in GitLab.** GitLab may publish other drafts on the MR too.

After an interruption or partial submission, reopen **Review & send**. Choose **Check delivery** if available to check pending comments without resending them. **Staged in GitLab** and **Delivery unconfirmed** comments stay locked until Zerune can verify delivery. **Posted** means delivery is confirmed. Reselect only the comments that were marked **Not sent**.

#### Review a request on its own page

Open **Pull requests**, choose a local project and select a request. **Changes** opens the published diff on a full page, even without a chat. Your checkout stays untouched. **Back to requests** returns to your place in the filtered list.

**Changes** shares chat’s Review controls. Pick a file, switch between **Single file** and **Continuous**, compare changes side by side or inline, and mark files **Viewed**. Read the description and checks in **Overview**. In **Discussions**, select a current line comment to jump to its code. **Outdated** threads remain readable.

Use **Add a private comment** for a general note, the gutter `+` for a line or range, or **Reply** on a thread. Saved drafts stay private to your account and this request across restarts.

**Check for updates** keeps the displayed revision pinned until you choose **Update**. Zerune keeps **Viewed** marks when it can verify that both sides of the file are unchanged. If a draft says **Needs a new location**, select its new lines in **Changes** and confirm the move. Open the latest revision before approving it.

#### Preview and publish

Choose **Post now** in **Draft actions** to preview one comment or reply. The **Review** button shows the pending count. Open it to select drafts, add a summary and choose **Comment**, **Approve** or **Request changes**. Uncheck any drafts or summary you want to keep private before submitting. Available decisions depend on the provider, your permissions and the request status. **Request changes** requires a summary.

Check the account, destination, revision, locations and text before choosing **Post comment** or **Submit review**. Anyone who can read the request can see what you post. **Cancel** keeps your drafts.

If only part of a review posts, check which items succeeded and review the remaining drafts separately. If delivery is uncertain, check GitHub or GitLab and choose **Check delivery**. Zerune checks without resending. Drafts stay locked while delivery is unconfirmed.

#### Ask an agent

Choose **Discuss** (stars icon) on a published comment to open a chat preview with its thread. For a code selection, choose **Ask an agent**. Check **Include private draft** for each note you want to share, then choose **Open chat**. The chat opens on the same revision with an unsent prompt. Use **Back to PR** in the same window before closing it. Return bookmarks don’t survive a restart.

#### Open a request from a session

From an existing session, run **Open PR or MR**. Enter the request URL or source branch, or leave the field blank for the current branch.

Choose **Settings → Preferences → Navigation → Projects**. Click the PR or MR badge on a pinned tab or session row to open the current branch’s request in your browser.

## Run from source

Run the following commands from the repository root.

```sh
cargo build --locked --manifest-path apps/agent-engine/Cargo.toml --target-dir apps/agent-engine/target
cargo run -p opencode-desktop -- --live
```

For fast local iteration (skips debuginfo, Office fonts, and standalone story modules, and enables Psychoscript JS `--plugin-hot` live reload):

```sh
scripts/dev-fast.sh          # macOS / Linux
pwsh scripts/dev-fast.ps1    # Windows
```

To scaffold a new Psychoscript JS plugin (`plugins/<id>/`) or decoupled Rust feature crate (`features/<id>/`), run `scripts/new-feature.sh` (or `pwsh scripts/new-feature.ps1`). See [docs/fast-builds.md](docs/fast-builds.md) for profiles, `sccache`, and fast linkers, and [`crates/opencode-plugin-spec/docs/writing-a-plugin.md`](crates/opencode-plugin-spec/docs/writing-a-plugin.md) for the plugin guide.

### Other targets

| Target | Command |
| --- | --- |
| **Standalone `session-view` playground** (no server) | `cargo run -p session-view --example read_only` |
| **Local macOS `.app`** (`~/Applications/Zerune.app`) | `apps/desktop/scripts/dev.sh` (or `--release`) |
| **Browser `wasm32`/WebGPU** (`apps/web`) | `pwsh scripts/web.ps1` |

> **Release builds:** `--profile release` is what ships — fat LTO, one codegen unit, plus the PGO profiles in `apps/desktop/pgo/` via `pwsh apps/desktop/scripts/release.ps1` (Windows x64) and `apps/desktop/scripts/build-app.sh` (Apple Silicon macOS). A plain `cargo build --release` omits the PGO profile and takes 25–60 minutes and ~10 GB RAM for one `rustc`. Use `--profile release-quick` or `--profile release-thin` for fast optimized iteration ([docs/fast-builds.md](docs/fast-builds.md)).

## Architecture

Organized by **progressive disclosure** across four tiers: start at Tier 1 and step down only when a feature needs lower-level metal. Full crate inventory, dependency graph, and wiring guide live in [ARCHITECTURE.md](ARCHITECTURE.md).

<p align="center">
  <picture>
    <source srcset="docs/assets/architecture-dark.svg" media="(prefers-color-scheme: dark)">
    <source srcset="docs/assets/architecture-light.svg" media="(prefers-color-scheme: light)">
    <img src="docs/assets/architecture-light.svg" alt="Zerune four-tier progressive disclosure architecture" width="100%">
  </picture>
</p>

| Tier | Path | Purpose |
| --- | --- | --- |
| **Tier 1** | `plugins/*` | Built-in Psychoscript JS plugins (panels, dialogs, commands, server sources); hot-reloads without touching Rust |
| **Tier 2** | `features/*` | Decoupled Rust feature crates (`opencode-feature-*`) with zero cross-feature deps and non-generic `&mut dyn *Host` boundaries |
| **Tier 3** | `crates/*` | Shell kernel (`opencode-kernel`), UI foundation (`opencode-ui`), headless runtime (`opencode-runtime`), platform/storage/search/i18n/plugin-runtime libraries, and embeddable crates (`session-view`, `opencode-code-view`, `opencode-kit`, `rune-parts`, `terminal`, `browser-pane`, `office-preview`, `project-icon`, `hex-client`, `otlp-lite`) |
| **Tier 4** | `apps/*` | Host shells and packaging: `apps/desktop` (`opencode-desktop` lib + native bin), `apps/web` (`opencode-web` wasm32/WebGPU), `apps/installer` (`opencode-rune-setup`), and `apps/browser-engine` (on-demand CEF sidecar, excluded from workspace) |

<details>
<summary><strong>Embedding <code>session-view</code> in another Rune app</strong></summary>

<br>

Pin both Git dependencies to the same Zerune commit and use its Rune revision.

```toml
opencode-kit = { git = "https://github.com/aohoyd/zerune", rev = "<rev>" }
session-view = { git = "https://github.com/aohoyd/zerune", rev = "<rev>" }
```

Hold a `session_view::ViewState` on your app state (calling `view.setup(waker, headless)` during setup), implement `session_view::TimelineHost` (using `session_view::delegate_view_state!` for the state accessors), drive `session_view::poll(s, now, tx)` each frame, and render `session_view::read_only(s, p, id, transcript)` or `session_view::timeline_area(s, p, id, transcript, pills, header)` alongside `session_view::overlays(s, p, cx)`. See [`crates/session-view/examples/read_only.rs`](crates/session-view/examples/read_only.rs) for a complete minimal host.

</details>

## Checks

This workspace has no automated tests (see [AGENTS.md](AGENTS.md)). Verify changes by running the app and the cheap pre-push guardrails (architecture layers, file size, folder shape, dialog sizes, and generated tables; rules in [ARCHITECTURE.md](ARCHITECTURE.md)):

```sh
scripts/guardrails.sh          # macOS / Linux / Git Bash
pwsh scripts/guardrails.ps1    # Windows PowerShell
```

Run `scripts/clippy.sh` separately for workspace-wide `-D warnings` checks across feature sets.
