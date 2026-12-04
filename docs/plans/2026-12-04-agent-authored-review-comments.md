# Agent-authored PR and MR review comments

**Goal** — From a running review, an agent can leave a durable local finding on a diff line or on the review as a whole. A user opening the review sees the author, severity and body.

**Base** — dev@8f611e2f. This is the agent-authoring slice of the [review comments plan](2026-12-04-review-comments.md). The [shared design](2026-12-04-review-comments-design.md) also covers subsequent user actions. Build only the review identity, storage and rendering needed for this slice. Later pin, send, history and forge publication actions consume these same records.

The [current implementation map](2026-12-04-review-comments.md#current-implementation) links the Psychoscript finding tool, panel actions and publication modules corresponding to the historical steps below.

## 1. Bind the review to the session doing the work

- [x] Start at **Review in chat** in `plugins/review/ext_requests.luau`. Today it opens a new draft with review text. Trace `Layout:NewDraft` from `apps/desktop/src/plugin_host/services/ui.rs` through `plugin_host/bridge/requests.rs` and first submission. Carry structured review context across draft promotion and bind it to the resulting session before its agent can call tools. For **Open PR or MR** in an existing session, capture the selected review at prompt submission and supply the snapshot reference to that turn, including ordinary typed prompts. Queue the reference with the prompt so later dispatch uses the same revision. A board preview has a temporary board key and cannot own an agent comment.
- [x] Capture the owning server and session, canonical request URL and the precise base/head revision pair. Include a snapshot reference in the review prompt that can be echoed by the agent. Resolve that reference under the caller’s trusted session. When the user changes tabs, closes the panel, switches requests or refreshes revisions mid-review, a delayed call must either reach the original snapshot or return a stale-context error. Never derive the destination from the selected tab or parse editable prompt text to grant ownership.
- [x] Use the shared annotations record from the parent plan if available. Otherwise implement its minimal durable subset here with stable ID, review identity, agent author, severity, body and placement. Keep snapshot metadata available independently of the visible plugin view. Preserve existing file-draft storage and restore behavior. Verify persistence by closing and reopening a review.

## 2. Register one local tool

- [x] Register the proposed `add_review_comment` beside `open_diff` in `plugins/review/init.luau`, preferably with the handler in a feature-owned sibling module. Use the existing plugin MCP dispatch. Its Luau call context exposes sessionId and directory. Trace server ownership at the dispatch boundary and extend it narrowly if necessary.
- [x] Require a snapshot reference, nonblank body, severity (`info`, `warning`, `critical`) and a tagged placement. General placement needs no coordinates. Inline placement identifies a request-relative path, old/new side and a 1-based inclusive line or range. Reject unknown levels, inverted ranges, unknown paths and coordinates outside the selected side of a review hunk. Resolve deleted and renamed paths from snapshot metadata.
- [x] Example input for the proposed contract:

  ```json
  {"review":"<snapshot reference>","severity":"warning","body":"A failed save discards the edited draft.","placement":{"kind":"inline","path":"src/editor.rs","side":"new","startLine":42,"endLine":44}}
  ```

- [x] Return the comment ID after successful insertion. Derive agent attribution from the invocation. Insert directly into the review store. Existing `Comments:Add` targets the active session and creates a composer attachment, so retain that API for its existing callers. If a new host operation is required, define its typed contract and regenerate affected plugin artifacts.
- [x] Teach the review prompt to report individual findings with the tool, using general placement for cross-file findings. Describe Info as an observation, Warning as a concrete issue worth addressing, and Critical as a severe issue requiring attention. Only successful calls count as posted. Tool errors should tell the agent which input or review context needs correction.

## 3. Display and verify

- [x] Pass request identity and real file/side coordinates through `plugins/review/panel.luau` and the custom diff renderer. Request previews currently pass a nil file. Render inline records at their anchored side and range. Show general findings at review level. Preserve an older finding's original location if a refresh invalidates its anchor. Refresh the panel when the store changes without switching the user's tab or file.
- [x] Render author, visible severity text and a theme-aware tint. Use Zeron's `ext_review_bubble.luau` as a presentation reference only. Reuse Rune's card styles and localization. Consult the official app source for existing comment card behavior and cite it where touched.
- [ ] Build and run the desktop app. From **Review in chat**, create all three levels, including a general finding and one on a deleted line. Verify the cards immediately, after restart, and after sending an unrelated prompt. Check that the composer stays empty and that a same-named local file has no review finding.
- [ ] Repeat with an ordinary typed “review this PR” prompt in an existing session and with a queued prompt. Switch PRs while its agent is working, hide the panel, submit stale and malformed anchors, and check that errors leave no partial comment. Verify a successful tool result identifies the record shown in the original review. Run repository guardrails and check the web build for shared Rust changes. Record the live paths actually exercised. Follow the repository's build-and-run verification policy.
