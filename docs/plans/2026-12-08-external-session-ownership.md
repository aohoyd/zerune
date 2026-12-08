# External session ownership, titles, and chat references

**Base** `dev@257bbc624`
**Goal** Give Codex and Claude sessions stable standard Rune session IDs, editable and generated names, and readable references from the existing composer.

## Context and approach

The desktop and standalone Rust agent engine currently infer ownership from the ID string. The engine's SQLite journal already records the harness and provider resume token. Native child views derive their identity from the parent journal and tool call. The mention picker accepts ordinary OpenCode-shaped IDs, while the external prompt builder currently recognizes file and code-reference pills. Integrate with these paths. Preserve existing uncommitted startup/watch work.

## Implementation and verification

### Task 1: Ownership and projected children

- [x] Inventory every prefix-based decision. Use the journal as authority for engine-owned sessions and persist an ordinary child ID with a unique parent/call mapping. Expose a desktop ownership snapshot for hot paths and a background lookup for cold deep links. Handle an unresolved lookup explicitly during startup. Check local and remote routing, fixture behavior, parent/child navigation, and guards on destructive operations.
### Task 2: Restartable ID conversion

- [x] Inventory actual persisted session-key fields across SQLite, desktop storage, saved tabs, drafts, event payloads, worktree operations, and attachments. Coordinate exclusive upgrade with old managers and multiple windows. Persist a collision-checked map, retaining valid inner IDs where possible. Include pending call bodies and replies, attachment paths in journal metadata, and historical projected children reconstructed from the journal. Verify source and destination on resuming a file move. Rewrite structured references and hashed attachment paths while preserving user prose, provider IDs and resume tokens. Commit database changes transactionally. Track filesystem and desktop migration phases and retire the map only after all durable consumers are migrated. Verify on disposable data with a restart between phases and SQLite foreign-key checks, reopening an attachment and delivering a queued prompt. Previously copied external links with old IDs expire.
### Task 3: Standard ID creation and routing

- [x] Switch desktop starts, MCP-created chats and projected children to standard IDs. Remove legacy format decisions from runtime paths. Verify newly created sessions, resume, archived sessions, delete, and restored tabs through the normal app and sidecar entry points.
### Task 4: Manual rename

- [x] Trace the existing desktop rename action and official app behavior. Route external renames to a durable engine title and publish updates to all windows. Represent title provenance explicitly so replay and background work respect user edits. Verify rename, restart and search by title.
### Task 5: Automatic titles

- [x] Use the pinned harness title-only driver in an isolated background run from the first user request after first output or completion of a live first turn. Replay must never trigger generation. Select an available Luna or Haiku model for the owning harness. Bound failures and use the prompt fallback. Commit a generated title only if still eligible, atomically. Verify an unavailable model, a concurrent manual rename and that the original conversation resumes on its own model.
### Task 6: Chat references

- [x] Reuse the existing session pill. Resolve selected stable IDs at the send boundary, including OpenCode-backed and external targets exposed by the picker. Bind each selected reference to its source server or local engine. Read OpenCode context through its owning server and external context from its journal. Resolve external references on the desktop before sending to an OpenCode conversation. Persist selected references with queued sends and replay. Give the receiving harness bounded read-only context for explicitly referenced chats, retaining existing restrictions on messaging and delegation. Verify both harnesses, unrelated sessions, unavailable targets, and queued sends.
### Task 7: Final verification

- [x] Build the desktop and standalone agent engine, run repository guardrails, and exercise an isolated upgrade and fresh profile in the app. Follow the repository's application-only verification convention. Record which live harness scenarios were exercised. Keep the user's active profile untouched during development.

## Verification results

Both development binaries built and all 12 repository guardrails passed. Isolated desktop runs rendered a fresh and an upgraded profile. The upgrade recovered a crash-kept draft from a saved window. A separate interrupted migration preserved attachment bytes, queued input and provider resume tokens, and passed SQLite foreign-key checks. Twenty batches of six concurrent cold bridge opens succeeded.

The desktop's inline rename updated the displayed title and the engine journal. Mixed OpenCode and external chat pills reached a parked Claude send and an edited queue item on an isolated OpenCode server. A real unauthenticated Claude CLI exercised title fallback. Successful authenticated generation and model-side continuation of an upgraded conversation remain unverified. Previously copied external links to legacy IDs expire at upgrade.
