# Zeron dependencies for Zerune

These local crates come from [Zeron v0.3.33](https://github.com/zeronsh/zeron/tree/e981fe436f09d4dc4a24da09f67bfb9a97c95f03).
The standalone agent engine resolves them by path and locks their dependencies in
`apps/agent-engine/Cargo.lock`.

| Local crate | Upstream directory | Scope |
| --- | --- | --- |
| `zerune-proto` | `crates/proto` | Protocol types and serialization |
| `zerune-harness` | `crates/harness` | Harness drivers and their embedded scripts |
| `zerune-voice-media` | `crates/voice-media` | Installed Codex helper discovery and control used by the harness |

The local manifests resolve upstream workspace dependencies explicitly. The import
omits tests, fixtures, development dependencies and the separate voice service.
Claude's refresh lock uses the Rust standard library to update directory timestamps.
Keep upstream wire names, environment variables and provider identifiers stable
when updating the Rust crate names.

Zerune adds optional `toolResult.metadata` and an OpenCode `toolProgress`
event for Code Mode scripts. The adapters accept structured `execute` results
from OpenCode, Codex MCP, Claude Code and ACP. They leave console output as text.
The journal keeps at most 512 KiB per snapshot and budgets 1 MiB of progress
per script. The terminal result has an independent budget.

The [MIT license](LICENSE) covers Zeron code. The voice helper also includes
code adapted from OpenAI Codex under [Apache 2.0](NOTICE.md). The engine
embeds both notices and prints them with `zerune-engine --zeron-notices`.
