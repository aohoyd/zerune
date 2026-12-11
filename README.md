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

### Upstream OpenCode (Rune) downloads

These packages come from Anomaly’s upstream `dev` channel.

| Platform | Download (`dev`) |
| --- | --- |
| **macOS** | [Apple Silicon (`.dmg`)](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-mac-arm64.dmg) · [Intel (`.dmg`)](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-mac-x64.dmg) |
| **Windows** | [x64 setup](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-win-x64.exe) · [arm64 setup](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-win-arm64.exe) |
| **Linux x64** | [AppImage](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-linux-x86_64.AppImage) · [DEB](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-linux-amd64.deb) · [RPM](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-linux-x86_64.rpm) |
| **Linux arm64** | [AppImage](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-linux-arm64.AppImage) · [DEB](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-linux-arm64.deb) · [RPM](https://opencode.ai/update/api/dev/desktop/opencode/opencode-desktop-linux-aarch64.rpm) |

<sub>Set <code>chmod +x</code> on Linux AppImage files. macOS, Windows, and Linux AppImage <code>dev</code> builds (blue **OpenCode Dev** app) auto-update in the background. Want to test a pull request alongside <code>dev</code>? See <a href="docs/trying-opencode-rune.md">docs/trying-opencode-rune.md</a>. Release channels and signing: <a href="docs/releasing.md">docs/releasing.md</a>.</sub>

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
- **Real native engines.** **Ghostty-VT** (`libghostty-vt`) terminal tabs, virtualized syntax-highlighted code and split diffs (`opencode-code-view`), native GPU ```` ```ui ```` generative UI and vector diagrams (`rune-parts`), lazy-downloaded Word/Excel/PowerPoint previews (`apps/office-engine` + `office-protocol`), local **Hex** voice dictation (`hex-client`), crash-safe SQLite with an mmap draft journal (`opencode-storage`), and 64 locales with RTL.
- **0 ms UI iteration.** Built-in Psychoscript JS plugins (`plugins/*`) reload live in place with `--plugin-hot` without touching `rustc`.
- **Headless eyes, zero tests.** By policy, this workspace (`packages/desktop`) has no automated tests or mocks (*"Application code is truth"*, see [AGENTS.md](AGENTS.md)). The binary renders any scene or 111-story playground view offscreen to PNG (`--snap`), dumps its live element tree (`--tree`), and replays scripted input (`--script`).
- **Weird things built right in.** Pull on the final `e` of the wordmark on a new-session tab — something lives inside it, and pulling it out pops the letters into an 800-pin 3D GPU board and Brick Breaker with synthesized sound (`features/egg`). Press `⌘⇧⌥R` (`Dev › Rewind`) to enable Rewind recording (off by default), then press it again to freeze the last minute of layout frames and scrub a glitch frame by frame.

The desktop app also supports [local Codex and Claude Code sessions](apps/agent-engine/README.md).

In **Settings → Appearance → Theme**, **Cendre**, **Cendre Medium**, and **Cendre Soft** each keep their dark palette in both appearance modes.

### Review branch and working-copy changes

Open the session’s **Review** panel and select **Branch changes** to compare the current checkout with its merge base. The diff includes branch commits, staged and unstaged edits, and nonignored untracked files. Local branch comparison requires Git on PATH. On a local desktop checkout, click the base branch button to choose a local or remote-tracking ref. Rune remembers your choice for that repository and branch. Without a usable saved choice, the base defaults to the current local branch, so Review shows uncommitted changes. Pick another base to include branch commits. On detached HEAD, Rune falls back to the remote default when available. **Git changes** shows the current uncommitted changes.

Use **Review in chat** to prepare a review request in the session composer. Once sent, the agent can record individual findings in Review. In ordinary chat, open an assistant message’s menu and choose **Add to review** to promote a finding. **Open in review** returns to the saved thread. Findings can appear beside a hunk, under a file outside the diff, or under **General comments**. Changing source or base keeps the thread in the session until you resolve it.

#### Ask about a hunk

In a session’s local Review panel, select lines in the unified or split diff to attach them to chat. Expand **Comments** to browse session findings and file notes. The composer shows the selected file and range. Remove the attachment from the draft with its close button.

Send or queue the question to capture the displayed patch. Rune rechecks the selection if the comparison changed. If the selected content changed or its new location is ambiguous, the draft stays open for reselection or removal. Queued and retried messages use the captured text. Capture includes up to 512 patch lines within a 64 KiB budget and marks truncation in the attachment. Agents can use `open_diff` to highlight a related range on either side while the next draft keeps its own selection.

### Review pull and merge requests

On desktop, open **Pull requests**, choose a local project, and select a request to open its diff in the native **Files Changed** panel. In a session, run **Open PR or MR**. Enter the request URL or source branch, or leave the field blank for the current branch. Click the request title to open it on GitHub or GitLab. Hover over the title for the request number, branches, and author. **Review in chat** starts a draft pinned to the displayed revisions. Sign in with `gh` for GitHub or `glab` for GitLab. For self-managed GitLab, authenticate `glab` with the instance that hosts the repository.

Expand **Comments** at the bottom of the file list to read forge discussions and local findings. Select a line comment to jump to its location in the displayed revision. In the session that owns a review, use the diff gutter to add a line comment. Open a local comment’s actions to pin it, send it to the agent, or preview a post to the PR or MR.

With vertical tabs enabled and **New navigation** turned off, choose **Settings → Experimental → Organize vertical sidebar → Projects**. Click the PR or MR badge on a pinned tab or session row to open the current branch’s request in your browser.

## Run from source

Run all `cargo` and `scripts/*` commands below with `packages/desktop` as the working directory (`cd packages/desktop`), or run `bun run dev:desktop` from the monorepo root:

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

Add git dependencies from `anomalyco/opencode` pinned to a commit rev matching your `anomalyco/rune` pin (Cargo resolves workspace crates in `packages/desktop/crates/*` by package name):

```toml
opencode-kit = { git = "https://github.com/anomalyco/opencode", rev = "<rev>" }
session-view = { git = "https://github.com/anomalyco/opencode", rev = "<rev>" }
```

Hold a `session_view::ViewState` on your app state (calling `view.setup(waker, headless)` during setup), implement `session_view::TimelineHost` (using `session_view::delegate_view_state!` for the state accessors), drive `session_view::poll(s, now, tx)` each frame, and render `session_view::read_only(s, p, id, transcript)` or `session_view::timeline_area(s, p, id, transcript, pills, header)` alongside `session_view::overlays(s, p, cx)`. See [`crates/session-view/examples/read_only.rs`](crates/session-view/examples/read_only.rs) for a complete minimal host.

</details>

## Checks

This workspace (`packages/desktop`) has no automated tests (see [AGENTS.md](AGENTS.md)). Verify changes by running the app and the cheap pre-push guardrails (architecture layers, file size, folder shape, dialog sizes, and generated tables; rules in [ARCHITECTURE.md](ARCHITECTURE.md)):

```sh
scripts/guardrails.sh          # macOS / Linux / Git Bash
pwsh scripts/guardrails.ps1    # Windows PowerShell
```

Run `scripts/clippy.sh` separately for workspace-wide `-D warnings` checks across feature sets.
