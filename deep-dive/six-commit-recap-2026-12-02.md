# How six commits changed the Zerune fork

2026-12-02 · Mid-level architecture recap · `bd8845d7..08fc73ed`

The series changed 151 distinct paths. The executable rename reached the most files. The access picker changed the most behavior shared with other Rune applications, because a choice in the composer now affects prompt admission, session permissions, retries, and approval dialogs.

The upstream reference here is `3aff7f16`, the `anomalyco/opencode-rune` revision already merged into this fork before the series. The middle column counts paths touched by each commit that existed at that revision. It measures where a future merge can overlap, including documentation and generated files. Some of those paths already contained fork edits. The six commits are local changes to the fork.

| Commit | Upstream paths / paths touched | Main boundary |
|---|---:|---|
| `5f7723e8` | 82 / 83 | Product identity across packaging, installation, and updates |
| `1b872785` | 0 / 1 | Local macOS build and install command |
| `df0d5cf3` | 8 / 9 | Wordmark geometry inside the existing Easter egg |
| `f8d951fa` | 9 / 16 | Local harness usage exposed through the plugin contract |
| `b9458bd8` | 3 / 8 | Composer selections delivered to a specific native harness |
| `08fc73ed` | 30 / 37 | Backend-enforced access and independent Plan selection |

## 1. Rename the launcher and release packages — `5f7723e8`

The installed product becomes **Zerune**, with `zerune` as its desktop executable. The Cargo package remains `opencode-desktop`. Build scripts, installers, CI, smoke checks, updater logic, web branding, and plugin-facing text all needed the new name because they either produce the binary, locate it, or describe it to the user. The fork-specific macOS agent bundler also signs the nested sidecar with the selected identity and propagates signing failures. [Desktop manifest](../apps/desktop/Cargo.toml) · [Release workflow](../.github/workflows/release.yml) · [Sidecar bundling](../apps/agent-engine/bundle-macos.sh)

The migration has a longer life than the branding. Linux installs an `opencode-rune` compatibility symlink. Windows ships a legacy launcher alongside `zerune.exe`, both loading the shared desktop DLL, and retains the old install folder. Browser profiles also depend on executable paths. Future packaging merges need to account for processes and data created by an earlier release. The review identified three concrete gaps: divergent browser profiles on Windows, updater cleanup that checks only one of the two Windows launchers for use, and a previous macOS updater that looks for the old executable when recording a quit-time update. [Linux package](../apps/desktop/scripts/package-linux.sh) · [Windows launchers](../apps/desktop-thin/src/main.rs) · [Browser profiles](../crates/browser-pane/src/profile.rs) · [Windows cleanup](../features/updater/src/windows/bundle.rs) · [macOS update receipt](../features/updater/src/mac.rs)

## 2. Add a local macOS install command — `1b872785`

`scripts/install.sh` builds `zerune`, reads its executable path from Cargo’s JSON output, and passes that path to the existing bundle script with `--live` to install and launch it. It accepts `--release` and an optional signing identity. Reading Cargo’s output makes a custom target directory work without a second copy of Cargo’s path conventions. The only new file is a fork-owned wrapper. Its dependencies on upstream are the package and binary names and the bundle script’s command-line interface. [Install helper](../scripts/install.sh) · [Bundle entry point](../apps/desktop/scripts/bundle.sh)

## 3. Rebuild the interactive wordmark — `df0d5cf3`

The graphic on the new-session page is also game geometry. Its letter shapes determine where pins appear, where the creature can hide, and where the pointer can grab it. This commit defines the six letters of “Zerune” once as rectangles. The static renderer and GPU drawing code consume the same shapes, and the pin board rasterizes them into a 58-by-14 grid. The final “e”, reveal distances, and hit targets move with the shorter wordmark. [Letter geometry](../features/egg/src/logo.rs) · [Layout and hit targets](../features/egg/src/view.rs) · [Pin generation](../features/egg/src/pins/mod.rs)

The change stays inside the existing `egg` feature. Eight upstream files adapted their geometry and one fork-owned file supplies the shapes. During a sync, an upstream animation or Brick Breaker change can apply cleanly while reintroducing a coordinate or letter index calculated for the eight-letter OpenCode logo. [GPU drawing](../features/egg/src/draw.rs) · [Brick Breaker](../features/egg/src/brick/mod.rs)

## 4. Show context usage and account allowances — `f8d951fa`

Two numbers beside a conversation have different owners. **Context occupancy** belongs to the individual conversation and arrives through harness events. **Subscription allowance** belongs to the account and can be shared across conversations. The agent sidecar reads account usage from the active provider. Desktop shares a probe per harness, tracks in-flight reads and backoff, and takes context values from the session’s events. The context plugin renders a weekly remaining allowance when the provider supplies that window. [Sidecar account reader](../apps/agent-engine/src/usage.rs) · [Desktop probe](../apps/desktop/src/session/agents/usage.rs) · [Context indicator](../plugins/context/indicator.js)

Provider-specific work stays in the fork’s agent integration. The upstream-facing change is the optional plugin session data, including `contextTokens`, `contextWindow`, and `allowances`. Desktop’s Psychoscript bridge, watched-session invalidation, generated bindings, and the JavaScript renderer must agree on those fields. This is the contract to recheck after an upstream change to session snapshots. The indicator keeps the last successful allowance visible while a refresh is in flight. [Plugin contract](../crates/opencode-plugin-spec/contract.json) · [Session bridge](../apps/desktop/src/plugin_host/services/session.rs) · [Watch invalidation](../apps/desktop/src/plugin_host/services/watch.rs)

## 5. Carry commands and skills from the composer to the harness — `b9458bd8`

In a native Codex or Claude chat, `/` discovers commands and enabled skills for the active harness and directory. `$` narrows the list to skills. Picking a row inserts an editable token with a visible label and a hidden invocation identity. Rune sends the readable text and, when needed, an encoded version. The sidecar validates the identity against the owning harness and prepares its prompt through Zeron’s existing conversion code. The transcript keeps the text the user saw. This distinction matters when two projects have a skill with the same name or when the same label occurs twice and the user selected only one occurrence. [Desktop selection and encoding](../apps/desktop/src/session/agents/invocations.rs) · [Sidecar discovery](../apps/agent-engine/src/driver.rs) · [Send path](../apps/agent-engine/src/service.rs)

Only three upstream paths changed: the desktop slash and suggestion adapters and the shared composer-input slash feature. The fork owns catalog requests, stale-reply handling, token encoding, and native dispatch. Future upstream changes to suggestion triggers or editor replacement ranges deserve a check that a selected token still retains its identity through editing and sending. [Shared slash feature](../features/composer-input/src/slash.rs) · [Detailed invocation walkthrough](composer-harness-invocations-2026-12-02.md)

## 6. Enforce access policy independently of Plan — `08fc73ed`

The old Build/Plan selector represented one choice. The replacement controls two: **which actions need approval** and **whether the agent should plan**. The access chip lists the modes available to the backend. A separate Plan switch preserves the access choice and remembers the previous OpenCode agent, including a custom one. Drafts remember an access default per harness. A change to an existing session stays with that chat. [Desktop policy and selection](../apps/desktop/src/session/composer/pickers/access.rs) · [Shared picker host](../crates/session-view/src/pickers/host.rs)

The two backend paths do different work. **Codex and Claude** advertise their supported modes through the local sidecar and receive access and Plan separately on submission. **OpenCode** represents Plan as an agent and access as ordered session permission rules. Rune creates or updates those rules, reads them back, and sends the prompt after confirmation. A legacy session with unrecognized rules displays **Server policy**. The outbox includes access when deciding whether a restored prompt matches a retry, and the permission dock respects session-managed approvals even when a project has auto-accept enabled. [Native capabilities](../apps/desktop/src/session/agents/capabilities.rs) · [OpenCode enforcement](../crates/opencode-kit/src/access.rs) · [Outbox retry](../features/inbox/src/send_failed/outbox.rs) · [Approval handling](../features/timeline-extras/src/auto_accept.rs)

This commit has the most sensitive upstream dependencies. Shared picker and dock hosts give embedders default behavior, while changes to `opencode-kit` reach the common OpenCode client. The review found that a parent’s session grants can override a child agent’s denial, an interrupted agent switch can leave its temporary deny-all rule in place, and the saved-approval wildcard check can reject unrelated resources. Those are consequences of rule precedence and multi-request updates. A successful picker render or ordinary single-agent send does not establish those guarantees. [Permission construction and switching](../crates/opencode-kit/src/access.rs) · [Session operations](../crates/opencode-kit/src/session_ops.rs)

The installation helper has the smallest merge surface. The rename has the broadest footprint across platforms. For behavioral compatibility, the parts most worth revisiting during an upstream sync are the plugin session contract, editor token handling, and OpenCode’s permission and prompt-admission semantics.
