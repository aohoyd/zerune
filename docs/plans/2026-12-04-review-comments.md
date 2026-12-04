# Persistent PR and MR review comments

**Goal** — Let agents leave findings in a review and users keep, send and publish individual comments.

**Design** — [Review comment behavior](2026-12-04-review-comments-design.md)
**Base** — dev@8f611e2f
**Stack** — Rust annotations and desktop host, strict Luau review and change-request plugins, existing gh and glab clients.

## Current implementation

The Psychoscript [finding tool](../../plugins/review/ext_findings.js) calls `Comments.ReviewAdd`. The [Review panel actions](../../plugins/review/ext_comments.js) handle comments and inline annotations. The [publication flow](../../plugins/change-request/publish_comment.js) claims the comment and confirms the destination. The [forge adapter](../../plugins/change-request/post.js) resolves anchors, reconciles earlier attempts and posts the approved body. The steps below record the original implementation plan.

## Context and approach

The current Comments:Add contract creates both a line comment and a composer attachment. Saved comments use the opencode.comments namespace. The desktop inbox and queued-send paths can clear a session's saved comments. The review plugin owns the panel, and the change-request plugin has the provider identity, diff and revisions. Keep provider writes there and share review records through narrow host operations. Preserve existing file-draft and plugin behavior outside PR/MR reviews.

Implement in order and mark each item complete after verification. Follow AGENTS.md with explicit enum states, event transitions and caller-run effects. Verify with builds and live app flows. Before changing existing visible behavior, consult and cite the official app source at the affected site. Use Zeron only as a visual reference.

## Implementation steps

### 1. Persist comments with their review

- [x] Extend the annotations model and saved storage under features/annotations/src/line_comments. Identify a review by its owning session and canonical request identity. Give each comment a stable ID, author, body and either general placement or an inline range with side, paths and source revisions.
- [x] Represent visible, pinned, sent and pinned-sent placements with explicit transitions. Keep publication state independent. Decode legacy file drafts under their existing keys and preserve their restore behavior. Never infer ownership of old drafts from the currently open PR.
- [x] Open two requests in one session, switch back and restart. Check isolation and persistence.
- [ ] Open the same session and review in two windows. Edit a comment’s body in one window and pin it in the other. Confirm both show the edited body and the pin. Delete it from either window, confirm it disappears from both, then restart and reopen the review to confirm the deletion persists. This walkthrough uses local comment actions only.
- [ ] Verify restoration of a pre-existing non-review file draft.

### 2. Consume exactly the attachments sent

- [x] Trace immediate, queued, steer and receipt-based send through annotations, desktop session/inbox and features/inbox. Capture review comment IDs with the outgoing attachment snapshot and handle acceptance once. Preserve queued payload ownership across cancellation or restoration.
- [x] Replace bulk review cleanup with per-ID transitions. Keep failures retryable, retain comments created during a pending send and restore composer cards only when actually attached. Explicit resend creates a fresh attachment.
- [ ] Exercise send, queue and failure with a mix of pinned, unpinned and unrelated unsent notes. Verify the next ordinary prompt excludes consumed attachments.

### 3. Add an agent operation for local findings

Use the [agent-authored comments plan](2026-12-04-agent-authored-review-comments.md) for this step and its shared storage and panel prerequisites.

- [x] Register a review-local tool beside open_diff in plugins/review/init.luau through AddMcpTool, using the existing Rune catalog and dispatch. Accept body, severity and placement. Capture the server, owning session, canonical request and revision when launching the review prompt. Carry this identity into tool calls and validate it against the stored review snapshot even if the routed tab or selected request changes. Return a clear stale-context error when the snapshot cannot be resolved. Validate inline anchors against that review, reject invalid inputs and return the local ID.
- [x] Wire local-agent catalog policy where needed. Use the same annotations insertion path as the panel with an agent author and no automatic composer attachment. Preserve the existing Comments:Add API. Regenerate affected plugin contracts and types from their source.
- [x] Invoke it from a review session for all three levels and a general note. Verify that a delayed call carrying the first request’s reference after a switch cannot create a card in the second request.

### 4. Render and organize comments

- [x] Wire plugins/review/ext_requests.luau and plugins/review/panel.luau through the custom diff renderer. Request previews previously passed file = nil. Pass request identity, actual path, side and revisions into native comment creation. Extend the panel and native inline card actions with author, textual severity and theme tint. Provide general-note entry, a collapsed Sent section, Pin/Unpin and Send to agent. Retain existing edit/delete behavior where available. Localize new labels.
- [x] Reuse the same IDs and actions in the diff and history. Keep a pinned comment reachable from the panel if refresh removes its anchor, with the original location shown.
- [x] In the running app pin from history, unpin a sent note, create a general note and reopen the review. Verify placement and check the next prompt for an unexpected attachment.
- [ ] Exercise the stale inline card fallback after refreshing a request to a changed head.

### 5. Publish one selected comment

- [x] Add Post to PR/MR to inline, general and historical cards. Preview editable text, provider, target project/request and location. Bind the submitted draft to that destination across tab changes.
- [x] Expose a destination-bound publish operation via the change-request.review contract in plugins/change-request/init.luau. Resolve the captured destination independently of the visible request. Extend plugins/change-request/provider.luau with general and inline writes for each provider. For GitHub use the target repository and PR number plus the diff commit, side and line/range. For GitLab use the target project and MR IID plus the diff version's base/start/head SHAs, old/new paths and applicable line coordinates. Check provider capabilities for ranges, removed lines and renames.
- [x] Refresh and validate the anchor before submission. For stale or unsupported placement, offer an explicit general post. Preserve edited text on error. Use publication states for preview, submitting, confirmed and uncertain delivery. Suppress duplicate clicks, reconcile uncertain delivery before retry, and persist the confirmed remote link against the original local ID.
- [ ] Verify on designated development PR/MR destinations with authorized writes. Exercise inline and general publication, stale anchor, provider rejection and interrupted response. Check the returned link and ensure pin/send placement survives publication.

### 6. Verify the complete workflow

- [ ] Build and run the desktop app. Walk one finding from agent creation through pin, send, restart and publication, and a second through Sent history and publication. Check legacy non-review comments separately.
- [x] Run scripts/guardrails.sh, including plugin contract and locale coverage. Check the web build for changed shared Rust and ensure unsupported host capabilities produce an actionable UI state. Record which provider flows were verified live and any credentials or development destinations still needed.

## Execution record

The desktop and agent engine built successfully. All eleven repository guardrails, the WebAssembly build check and the browser clock check passed. The running desktop accepted general and inline comments, restored a saved comment after restart and displayed a real sidecar MCP finding for each severity. The tool rejected stale references and invalid hunk ranges. Sending a pinned comment retained it inline. Unpinning moved it into collapsed Sent history, and pinning it from history restored it to the review.

Switching requests in the same session hid the first request’s comments and switching back restored them. The next ordinary prompt excluded the previously sent note. Independent desktop runs opened editable previews for GitHub and GitLab and showed the correct request URL, placement and body. A deleted-line note retained its old-side coordinates after storage. Live provider creation, provider rejection and ambiguous network delivery remain unverified. No external post was authorized during this run.

An old-side finding on a deleted README line stayed off the same-named local file. After switching requests, an agent call carrying the previous request’s exact snapshot reference returned a stale-reference error and created no card on the new request. Queue Undo was subsequently exercised against a real local OpenCode server. A queued admission retained its review ID after desktop restart. Undo removed it from the server and restored the original body and location to a single composer attachment. Forced early receipt, midflight edit, retry and legacy file-draft restoration were not exercised live.

The code sweep fixed SQLite lock errors when multiple tool processes initialize a new agent journal. Eight concurrent MCP clients opened the same fresh journal and reached their requested tool operation.

The publication editor was exercised with both Enter and Shift+Enter. A three-line note survived save and restart and appeared intact in the editable publication preview. Per-window edits now merge against shared process storage. Simultaneous edits in two live windows were reviewed in code.
