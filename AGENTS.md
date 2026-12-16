# Zerune (`aohoyd/zerune`)

Zerune tracks `packages/desktop` from `anomalyco/opencode` at the repository root. It contains the apps (`apps/desktop`, `apps/web`, `apps/installer`) and shared Rust crates (`crates/*`). Any Rune app can embed these crates as Git dependencies.

## Code search with fff MCP

Use fff tools for every file search or grep in the current Git-indexed directory.
If you know the directory or module, include it in the first search.
For declarations, use `definitions_only`. Read more source only if the results need context.

## Where to make a change

Start with plugins. Move to the next tier only if the feature needs more control.
See [`ARCHITECTURE.md`](ARCHITECTURE.md) for the full crate inventory, dependency graph and "Which file do I touch?" guide.

To scaffold a plugin or feature, run `scripts/new-feature.sh` or `pwsh scripts/new-feature.ps1`.

### Tier 1. Plugins in `plugins/`

Write Psychoscript JS plugins in `plugins/*.js`. Use CommonJS and target `opencode-plugin-spec`.
`plugins/opencode.d.ts` provides the types. Plugins reload in place without Rust changes.

### Tier 2. Rust features in `features/`

Name feature crates `opencode-feature-*`. Keep them independent of each other.
Use non-generic `&mut dyn *Host` interfaces at feature boundaries.

### Tier 3. Shared libraries in `crates/`

- `opencode-kernel` provides the shell kernel. `opencode-runtime` provides the headless runtime.
- `opencode-ui` provides the foundation for the UI design system. `session-view` builds on `opencode-ui`. Never make `opencode-ui` depend on `session-view`.
- Other libraries cover platform support, storage, search, i18n and the plugin runtime.

Other Rune apps can embed `session-view` and `opencode-kit` directly.
Keep `opencode-desktop` assumptions about windows, tabs and sidebars out of `session-view`.
Keep app-specific concepts out of `opencode-kit`.

The other embeddable crates are `opencode-code-view`, `rune-parts`, `terminal`, `browser-pane`, `office-preview`, `project-icon`, `hex-client` and `otlp-lite`.

### Tier 4. Applications in `apps/`

`apps/desktop` (`opencode-desktop`) contains the shared desktop library (`opencode_desktop`) and a thin native binary (`main.rs`).
The root files handle startup and wiring. Domain code lives in `shell/`, `session/`, `workspace/`, `surfaces/`, `dialogs/`, `plugin_host/` and `stories/`.

Legacy `App` fields live in `shell/app_state.rs`. Put new feature state in `opencode_kernel::StateSlots`.
Register modal dialogs, Escape layers, commands and per-frame polls in `Feature::register`.

- `apps/web` (`opencode-web`) is a thin `wasm32`/WebGPU browser entry point. Depend directly on `opencode-desktop` and never duplicate `features/*` dependencies.
- `apps/installer` (`opencode-rune-setup`) bootstraps per-user installs on Windows.
- `apps/desktop-thin` and `apps/desktop-library` supply the packaged Windows build. `apps/installer/scripts/package.ps1` packages a thin `zerune.exe` that loads `opencode-desktop.dll` from the same directory. With `cargo run` or on other platforms, `apps/desktop` builds a single executable.

The root `Cargo.toml` excludes the standalone sidecars from the Cargo workspace.

- `apps/agent-engine` (`zerune-engine`) hosts local agents in its own Cargo workspace.
- `apps/browser-engine` (`opencode-browser-engine`) bundles CEF in a separate process.
- `apps/office-engine` (`opencode-office-engine`) is a BetterOffice + Vello binary that the app downloads on demand. It uses `crates/office-preview` and `crates/office-protocol`.

### Rune dependency

Pin the `anomalyco/rune` Git dependency in the root `Cargo.toml`.
Choose a revision from Rune's `dev` branch. Use that revision for every `anomalyco/rune` dependency and patch.
`scripts/arch-check.sh` enforces the single revision. By convention, land upstream fixes in `anomalyco/rune` first.

## No tests

This repository has no automated tests. Write application code only.
Do not write, fix or run tests of any kind.

> "Application code is truth, tests are a poor replica"
>
> Hona and Kit, Nov 10

This rule covers unit tests, `#[test]` and `#[cfg(test)]` code, `tests.rs` and `*_tests.rs` files, mocks, fuzzers, golden files, snapshots, motion audits, test benchmarks and CI test steps.

To verify a change, build the app and run it live, with `--fixture` or with a story.
Use stories and `--fixture` to inspect the app. Never turn them into assertions.

## Working here

### Local builds

For fast local builds, run `scripts/dev-fast.sh` or `pwsh scripts/dev-fast.ps1` with `--plugin-hot` for Psychoscript JS.
See [`docs/fast-builds.md`](docs/fast-builds.md) for build profiles.
On macOS, install the `.app` with `apps/desktop/scripts/dev.sh` (`apps/desktop/scripts/bundle.sh` / `scripts/mac-app`).

Keep personal paths (`/Users/<real-name>`), real session IDs and credentials out of code, scripts and commits.
The same rule applies to tailnet hostnames (`*.ts.net`), except `*.example.ts.net`.

### Before you push

Run the guardrails for your platform.

| Platform | Command |
| --- | --- |
| macOS, Linux or Git Bash | `scripts/guardrails.sh` |
| Windows PowerShell | `pwsh scripts/guardrails.ps1` |

The runner needs Bun or Node.js 18+. It does not need Python.
It runs the 14 checks in `scripts/guardrails/run.mjs` and exits with a non-zero status if any check fails.
See [`ARCHITECTURE.md`](ARCHITECTURE.md) for all rules and conventions.

### Architecture and file limits

`scripts/arch-check.sh` uses `cargo metadata` to resolve transitive dependencies.
All crate dependencies must point down the layers. Do not introduce cycles or dependencies between features.
Keep core crates isolated. `scripts/arch-check-exceptions.txt` lists temporary exceptions.

The script also enforces these rules.

- Use `#![forbid(unsafe_code)]` in core and feature crates, including `opencode-platform` and `opencode-plugin-spec`.
- Keep `<= 10` root `.rs` files in `apps/desktop/src/`.
- Never use `use crate::*;` anywhere under `apps/desktop/src/`.
- Keep `struct App` at `<= 94` effective fields. Count fields inside `shell/app_state.rs` and through any `Tracked` wrappers.
- Make `apps/web` depend directly on `opencode-desktop`. Do not duplicate `features/*` dependencies.
- Exclude automated tests, including `#[test]`, `#[cfg(...test...)]`, `tests.rs`, `*_tests.rs`, `*_test.rs` and `tests/`.
- The hard limit is `<= 800` lines per file in `apps/desktop/`, `features/` and hand-written workspace `crates/`.
- Name feature crates `opencode-feature-*`. Keep workspace manifests complete.
- Pin a single `anomalyco/rune` revision in the root `Cargo.toml`.
- Use CommonJS for built-in Psychoscript JS plugins. Do not use ESM `import` or `export`.

`scripts/file-size.sh` counts lines in every tracked `.rs` file under `apps/`, `crates/` and `features/`.
This includes `apps/web/`, `apps/installer/`, `apps/browser-engine/`, `crates/browser-pane/` and generated files outside `arch-check.sh` Rule 8.
The script warns at `> 800` lines. Its 1,500-line ratchet fails at `> 1500` unless `scripts/file-size-exceptions.txt` sets a ratcheted limit.

`scripts/folder-shape.sh` requires subfolders for files that share a prefix. It warns at `> 40` entries per folder and fails at `> 60`.

### Dialogs and cursors

`scripts/dialog-size.sh` requires an `opencode_ui::dialog::DialogSize` preset for every dialog.
Never set a dialog's own width or height.

| Preset | Size |
| --- | --- |
| `Normal` | 480 × 368 |
| `Large` | 680 × 600 |
| `XLarge` | 880 × 680 |

`session-view` re-exports the presets as `session_view::dialog::DialogSize`.
`apps/desktop` re-exports `opencode_ui::widgets::{sized, sized_modal}` through `crate::widgets`.

Match the official app's cursor for each element. Use the arrow on controls.
Use another cursor only where the official source specifies one.

Under `apps/`, `crates/` and `features/`, list every `.cursor(...)` call, text link (`.link`) and selectable text (`.selectable`) in `scripts/cursor-allow.txt`.
Use the format `path | kind | count | the official line that justifies it`.
`scripts/guardrails/cursor-allow.mjs` fails on unlisted calls, counts that differ or stale lines.

### Tables, plugins and engine revisions

`scripts/tables-check.sh` checks each source against its reference.

| Source | Reference |
| --- | --- |
| `apps/desktop/src/stories/order.rs` | `STORY_LIST` |
| `apps/desktop/src/shell/commands/order.rs` | Registered built-in commands |
| `crates/opencode-i18n/locales/rune/*.json` | `en.json` for coverage and unknown keys |
| `cargo run -q -p opencode-plugin-spec -- --check` | `contract.json` |

`scripts/guardrails/{plugin-props,external-open,engine-revision,office-engine-revision,text-clip,private-strings,motion-check}.mjs` enforce these rules.

- Every `ui.<node>` prop in a built-in plugin must exist in `contract.json`.
- Route external opens through `harness_log`.
- If you change browser engine inputs, bump `ENGINE_REVISION`. For office engine inputs, bump `OFFICE_ENGINE_REVISION`.
- Keep text descenders visible in all layouts.
- Keep private hostnames, CGNAT IPs and personal paths out of scripts and config files.
- Preserve the disclosure and motion rules in `crates/session-view/src/`.

### Network trust

`scripts/guardrails/net-trust.mjs` checks that every native HTTPS request and `wss://` socket trusts the OS root store through `crates/net-trust`.
Pair every `net_trust::agent_config*()` with `net_trust::build_agent(...)` or `connector_for(...)`.
This lets default native TLS clients share one `Arc<rustls::ClientConfig>`.

Browser requests use browser trust. `features/updater/src/engine.rs` keeps compiled-in roots as a fallback for retries.

### Separate compile checks

Run these checks separately from the guardrails.

- `scripts/clippy.sh` requires zero Clippy diagnostics (`-D warnings`) across the workspace and each feature set that compiles different code.
- `cargo check -p session-view --examples` checks that the standalone `session-view` examples build.
- `pwsh scripts/web.ps1 -Check` checks the `wasm32` browser build (`opencode-web`). It runs `scripts/web-clock.ts` to keep `std::time::Instant` and `SystemTime::now` out of that build.

## Official app

Use the official OpenCode desktop app as the reference for behaviour.
The source is at `https://github.com/anomalyco/opencode`, mainly in `packages/app`, `packages/ui` and `packages/desktop`.

If behaviour differs here or your change would alter what a user sees, read the official source.
Match its behaviour and cite the source file in a comment (for example, `packages/app/...`).
Keep a difference only if you judge the official behaviour to be a clear bug.
Explain the bug in a comment where the behaviour differs.

## Explicit state machines

Use an explicit state machine for any behaviour with modes or phases.
If you edit code that contains an implicit state machine, convert it in the same change.

This rule covers lifecycle, connection and reconnect, streaming, send/queue/steer, drag, popovers and menus, focus, dialogs, quit, update, animation and request/retry.
If the official app has a `*-machine.ts` for the same behaviour, match its states and transitions.

- Define one `enum State`. Give each variant only the data valid in that state so the type rules out illegal states.
- Never encode state through combinations of `bool`s, `Option`s, timestamps, counters, `dismissed`/`pending`/`loading` flags or high-water marks.
- Use one transition function, `step(&mut State, Event) -> Effects`. Return effects to the caller. Only the caller performs I/O, schedules timers, redraws or moves focus.
- Treat timer expirations and async completions as events.

## Motion and disclosure

Timeline disclosures must move smoothly without clipping or drift across Open, Shutting and Shut.
`scripts/guardrails/motion-check.mjs` checks the code. On PR builds, `apps/desktop/scripts/smoke-app.sh` checks the running app.

### Collapse and spacing

Build `.h(0.0)` collapse wrappers (`disclosure::body_slot`, `steps-box`, `summary-box`) with `col()` so they collapse along the main axis.
Never use `el()` here. It stretches children across the other axis on Frame 0.
Keep `.clip_soft(0.0)` on the enclosing growth row. Put standalone row padding `.pt(pt)` outside the folding inner box.

Trim the open state's bottom overhang inside `body_slot`. For a thought, the trim is `TRIGGER_INSET - prose_insets().1`.
Keep sibling `row_gaps` and external `.pb(...)` constant across Open, Shutting and Shut so siblings never jump on Frame 0.

### When to call `keep_on_screen`

When the timeline is pinned at the end, check `recall::Marks::is_header_stuck(header)` as the disclosure closes.
Emit `tx.keep_on_screen(header)` only if the sticky header is clamped at its `sticky_top` inset.
This applies to both outer and nested headers.
For on-screen folds, emit no `keep_on_screen` requests so `stick_bottom` stays pinned.

### `Drum` padding in 28 pt triggers

Inside 28 pt disclosure triggers, set `.pad_y(TRIGGER_INSET)` (`6.0 pt`) on `Drum`.
Its `16 + 2 * 6 = 28 pt` window must fit flush inside the opaque `p.bg_base` header.
Do not clip the top or let the fade bleed below the header.
In 36 pt status lanes, keep the default `WORD_PAD = 8.0`.

### Virtual rows and sticky headers

Pair every animated `.growth(...).virtual_rows(...)` stack with `.whole_rows()` to match the outer timeline's whole-point spacing.
Give each `.sticky_top(...)` header an opaque `.fill(p.bg_base)` unless it has an explicit `// motion-check: spacer` annotation.

## Memory and performance

Keep OS private memory at `<= 200 MB` while active and `~100 MB` while idle.
Never use `EmptyWorkingSet` to lower the reported figure.
See [`docs/memory-and-performance.md`](docs/memory-and-performance.md) for subsystem rules, `size_of` lock locations and plugin dormancy contracts.

### Memory metrics and allocators

| OS | Private memory metric | Allocator |
| --- | --- | --- |
| Windows | `Private WS` | `std::alloc::System` (`SegmentHeap`) |
| Linux | `RssAnon` | Patched `mimalloc` v3.3 |
| macOS | `phys_footprint` | `std::alloc::System` (`libmalloc`) |

On Windows, the ratio of `Private WS` to heap size is `~1.25×` with `SegmentHeap` and `~2.07×` with `mimalloc`.

On Linux, measure private memory with `RssAnon`. Never use `VmRSS` for this measurement.
Never switch Linux to glibc `System`. Pauses from `malloc_trim` disrupt 180 Hz frames.
Keep `.trim_c_heap_at_rest(true)` for C library arenas off the UI thread.

Keep allocator choices consistent across all 7 files.

- `apps/desktop/src/main.rs`
- `apps/desktop/Cargo.toml`
- `apps/desktop-library/src/lib.rs`
- `apps/desktop-library/Cargo.toml`
- `apps/desktop/layers/base.rs`
- `apps/desktop/layers/layers.txt`
- `apps/desktop/scripts/layers.py`

Use `.backdrop_blur()` only on transient overlays.
On macOS Metal, it sets `framebufferOnly = false` on `CAMetalLayer`, disables AFBC and pins ~42–135 MiB of AGX blit slabs.

### Hot structs and caches

Before you loosen a 64-bit `const _: () = assert!(size_of::<T>() ...)` lock, measure the impact on peak memory.
Box cold fields (`Option<Box<*Cold>>`), intern repeated strings and share `Arc` catalogs.
Update `retained_bytes()` and `apps/desktop/src/shell/perf/breakdown/`.

- Bound every cache and monotonic collection. Use `shrink_to` with hysteresis.
- When draining maps such as `inboxes`, remove keys with empty values.
- In `crates/opencode-kit/src/client.rs`, share `Server::agent` behind `Arc<OnceLock<...>>` and keep `ureq` buffers small.
- Run bounded sweeps periodically while the app is active. Sessions that stream or animate rarely reach `App::on_rest`.

### Plugin VMs and tab switching

Render persistent chrome natively. Neither the Command Palette nor `/` may wake idle JS VMs for bundled plugins.
Never call a full-panel `handle.Refresh()` on hover.

- Never throttle interactive spinners, scrolling or dragging.
- Keep visible tab switches at `0 ms` for single taps and held repeats. Never debounce them.
- Pack and deduplicate open sidebar tabs to keep switches at `0 ms`. Never evict them and show loading spinners.
- Keep live `workspace_panes.browser` panes attached until the tab closes.
- On rapid repeats, coalesce only invisible background HTTP/RPC side effects.
- When the user switches tabs or servers, cancel abandoned foreground fetches.

### Per-frame work with `Tracked` and `RetainedRegion`

Use narrow structural stamps to decide when to run `working.sync`, `panels.poll`, `browser.poll` and `browser_rpc.poll`.
Never hash all of `self.transcripts` or `self.sessions` for each streaming token.
Use `App::on_window_placement`. Never poll synchronous `placement()` at 2 Hz on stationary windows.

- Read cross-session state through `Tracked::untracked`.
- Key row stamps and resolvers on the displayed session. Never use `active_session_id()` for these keys.
- Cap ambient decorative loops at `30 fps` (`AnimRate::DEFAULT_ICON_FPS` / `AMBIENT_FPS`).
- Use `RetainedRegion` only for isolated leaf elements that update frequently. Never wrap scroll, sticky or input containers.

### Before you merge

If you change models, transcripts, caches, polls, GPU code, surfaces or plugins, complete these checks.

1. Run `scripts/guardrails.sh` or `pwsh scripts/guardrails.ps1`. Check the effective field limit (`struct App <= 94`) and the file size limits in `## Working here`. Use `StateSlots` for new feature state.
2. Confirm that all 64-bit `size_of` locks hold and no hot struct gained unboxed cold fields.
3. For each new or changed cache, verify the byte cap and eviction during activity and at rest. Check its export entry in `shell/perf/breakdown/`. Keep it separate from off-allocator rows and `memory.residency`.
4. Check hot paths for unwanted `Tracked` invalidations or wakes of dormant VMs.
5. Check for persistent `.backdrop_blur()` and `RetainedRegion` around scroll, sticky or input containers. Neither is allowed.
6. On Windows, never use `ReadProcessMemory` on untouched non-heap or GPU spans. Compare OS private memory (`Private WS` on Windows, `RssAnon` on Linux, `phys_footprint` on macOS), `heapLive` and `memory.breakdown` in `opencode-perf-*.json`.
7. Switch tabs rapidly with `Alt+Down`. Verify that switches stay instant (`0 ms`) and no lanes or spinners get stuck.

## Rust best practices

Keep code size and allocations low. Use strict provenance on desktop, in `wasm32` (`opencode-web`) and in sidecars.
See [`docs/rust-best-practices.md`](docs/rust-best-practices.md) for patterns and before/after examples.

### Compilation and code generation

- For generic `impl Into/AsRef` entry points of `>= 15` lines, split the code into a thin `#[inline]` wrapper and a non-generic inner function.
- For chunked `<R: Read, W: Write>` engines, erase the types with `&mut dyn Read` and `&mut dyn Write`.
- Move slow paths into separate functions with `#[cold] #[inline(never)]`.
- Use `Box::pin` for large cold sub-futures.
- Put `#[track_caller]` on `Index` and invariant helpers.

### Layout and allocations

Box cold payloads to keep `Result<T, E> <= 16 B` and hot enums `<= 128 B`.
Guard size locks with `#[cfg(target_pointer_width = "64")]`. Update `retained_bytes()` and `shell/perf/breakdown/`.

- Store immutable tails as `Box<str>`, `Box<[T]>`, `Arc<str>` or `Arc<[T]>`.
- Reuse buffers with `clone_from` and `shrink_to`.
- Pack optional indices as `Option<NonZeroU32>`.
- Compact vectors with `Vec::retain`.
- Use lazy `_else` thunks.

### Strings and Serde

Avoid `format!` for lookup keys and hot builders. Use tuples, `Display` adapters and single-pass `Cow<'_, str>` scans.
For ASCII bytes, use `eq_ignore_ascii_case` as a fast path. Preserve the same behaviour for Unicode.

- Stream JSON with `serde_json::to_writer`.
- Call `T::deserialize(&val)` without cloning `Value`.
- Mark borrowed `Cow<'de, str>` fields in wire types with `#[serde(borrow)]`.

### Loops, maps and math

- Narrow slices once before a loop with `chunks_exact`.
- Before you mutate `Tracked<T>`, drain `try_recv()` channels in bounded batches.
- For trusted internal keys, use `FxHashMap` or `FxHashSet` with `.entry()`. For untrusted inputs, use `HashMap` with `SipHash`.
- Use `select_nth_unstable*` and `sort_unstable*` only with deterministic tie-breakers.
- Prefer `x * x` over `powi(2)` or `powf(2.0)`. Prefer `[u8; 256]` lookup tables over byte ladders.
- Cache launch flags from `env::var_os` in `OnceLock`.
- Use `rune::time::Instant`. Never use `std::time::Instant` in `wasm32`.

### Locks and filesystem I/O

- Put `.lock()`, `.read()` and `.write()` in separate `let` bindings outside `if let`, `while let` and `match` headers.
- Swap and `drop` heavy collections outside locks.
- Prefer an OS `Mutex` with RAII unwind guards and Reserve-First over spinlocks.
- Check `#[must_use]` results from `flush()` (`let_underscore_must_use`).
- Use `DirEntry::file_type()` and scratch buffers from the caller.
- Preserve symlink protections with `O_NOFOLLOW | O_NONBLOCK` or `FILE_FLAG_OPEN_REPARSE_POINT`. Walk parent paths one component at a time.
- Respect the sidecar input hashes for `ENGINE_REVISION` and `OFFICE_ENGINE_REVISION`.

### Unsafe code and FFI

Keep `#![forbid(unsafe_code)]` in core and feature crates.
In platform and FFI code, follow these rules.

- Use `.addr()`, `.wrapping_byte_add()`, `without_provenance*` and `ptr::from_ref`. Never convert pointers to `usize` and back.
- For place projections, use `&raw const` and `&raw mut`.
- Use `read_unaligned` and call `.as_mut_ptr()` on the full slice.
- Use `u8` for boolean output parameters across FFI.
- Wrap handles immediately in `OwnedFd` or a Win32 RAII wrapper.

## Maintaining the fork

For comparisons, syncs and ports from `anomalyco/opencode` (`packages/desktop`), use the [upstream-sync skill](.claude/skills/upstream-sync/SKILL.md).
Codex loads the same directory through `.agents/skills/upstream-sync`.
For app behaviour, see "Official app". For Rune itself, see "Rune dependency".

### Commit history

Keep `dev` as a linear series of fork commits on top of the desktop history extracted from upstream `dev`.
Keep CI workflows out of Zerune. Keep local packaging and agent sidecar staging intact.
Rebase onto the pinned upstream commit. Preserve the order and purpose of the fork commits.
Fold each conflict resolution into the commit that owns the behaviour.
The fork-only range must contain no merge commits.

### Keep fork logic out of upstream files

**This rule applies to every fork change, including conflict resolutions.**
Fork logic in upstream files creates cleanup work at every sync.

Keep fork-specific state, policy, callbacks and fixtures in files owned by the feature.
Use an existing extension point whenever possible.
If you must change an upstream host, add only the wiring the feature needs.
For example, declare a module and make a short call at the decision point.
A Rust child module can use the host's private types without moving logic into the host.

Before you finish, review each upstream file you touched.
Move any fork logic into the owning feature in the same change.

Keep shared trait signatures and defaults compatible with other embedders.
Preserve persisted keys, enum representations, tool names and session ownership.

### Review after a sync

Review the final diff against the pinned upstream tree.
Check that each upstream host diff contains only required wiring.
Drop unrelated formatting changes and file moves.

Whenever upstream changes a host API, check the affected consumers even if the merge was clean.

| Consumer | Location |
| --- | --- |
| Local-agent sidecar | `apps/agent-engine` |
| Desktop integration for local agents | `apps/desktop/src/session/agents` |
| MCP catalog policy for local agents | `features/workspace-tools/src/rune_mcp/ext_local.rs` |
| Projects sidebar | `apps/desktop/src/shell/view/sidebar/project_panel` and its sibling `project_panel.rs` |
