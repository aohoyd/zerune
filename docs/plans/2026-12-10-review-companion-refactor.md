# Prepare Review for a chat companion

**Goal** — Let either chat surface attach the user's selected hunk and let an agent point back into Review. Keep the durable finding model and native viewer. Deliver the refactor before choosing a permanent chat layout.

**Base** — dev@83dcaeac3 plus the live branch review working-tree changes documented in [the preceding plan](2026-12-10-live-branch-review.md). Verify those APIs are present before implementation.

### 1. Establish a comparable performance baseline

- [ ] Use the same build profile, isolated repository, session and window size before and after each relevant change. Record idle and active private memory, live heap, frame times (including p95/p99), and input-to-highlight latency. Exercise a large patch with many open findings, selection dragging, streaming chat, and Review closed. Repeat runs to establish measurement noise.
- [ ] Record Git process counts and full-patch/text copies. Treat a repeatable regression beyond baseline variation as a release blocker. Report the absolute repository memory target separately; earlier headless measurements already exceeded it. Use a windowed run for exported memory breakdowns.

Use a disposable checkout with 100 changed text files, 20 spaced replacement hunks per file and 200 open findings. Include a second run with Review closed. Use the same machine, build profile, display refresh rate and local replay of streaming output. Warm up for 10 seconds, then replay the same 30-second selection-drag sequence five times per condition before and after the change. Record per-run p95/p99 frame times from the frame trace, pointer-event-to-highlight latency from input and presented-frame timestamps, and footprint/live heap from the existing performance monitor. Count Git spawns at the process launcher and patch-text materializations at the native-to-plugin boundary using temporary diagnostic counters. Require zero of both during dragging. Measure send-time capture separately at the configured attachment limit and report latency and bytes copied. For an existing metric whose median after the change exceeds the worst baseline run, repeat the paired runs and investigate any reproduced regression before landing.

### 2. Give Diff ownership of selection and reveal

- [x] In the native diff document expose a compact selection descriptor and a narrow change notification through the plugin contract. Cover whole hunks, smaller ranges, old/new sides and cleared selection. Scope descriptors by server, session, repository, document generation and source. Adapt Comments.ReviewLocalSelection to the same reader while preserving its existing contract.
- [x] Keep pointer-drag feedback native. Coalesce downstream updates and notify only interested consumers when the semantic selection changes. Composer preview needs a path and ranges; avoid serializing patch text, scanning findings or rebuilding the tree on selection movement.
- [x] Add reveal for file, hunk and side-aware range. Reuse native focus, validate ownership, and report exact, stale or unavailable results. Keep agent navigation/highlight independent from user selection. Route open_diff through reveal and honor its existing line argument while preserving file-only calls.

- [x] Give each hunk header an accessible **Attach hunk to chat** action usable by pointer and keyboard in unified and split views. It selects the complete replacement hunk on both sides. A normal line-range selection automatically previews the selected range. Moving focus to the composer retains the preview. Its remove action dismisses that selection for the draft until the user makes a fresh selection or explicitly attaches it again. Agent reveal never attaches or replaces a draft selection.
- [x] Extend the existing plugin MCP tool and register its counterpart in the local agent-engine catalog. Preserve existing file-only calls and interpret legacy `line` as a new-side line. Accept a repository-relative path, old/new side, inclusive start/end lines, and an optional captured comparison reference. Resolve in the initiating session; return exact, stale or unavailable plus the actual revealed range on success. Route plugin-host calls directly to the shared reveal operation and bridge sidecar calls to the same desktop handler, correlating replies with request and session IDs. Exercise the plugin-host and local sidecar tool entry points with an actual old-side deleted range.

For both agent routes, resolve the request before changing the view:

| Result | Evidence | Effect |
| --- | --- | --- |
| exact | The file or range exists in the requested comparison. For a captured target after a refresh, its content still matches uniquely on the requested side. Legacy requests without a capture address coordinates in the current comparison. | Reveal the file or highlight the verified range and return its actual coordinates. Preserve composer focus and the user's selection. |
| stale | The captured comparison changed and its target is missing, edited, or ambiguous. | Return the reason to the caller. Keep the viewport, highlight and draft as they were. |
| unavailable | The initiating owner, document, file or requested side cannot be accessed. | Return the reason. Keep the current view and draft in place. |

Desktop verification used an isolated checkout with a replaced line. Both a real plugin-host MCP WebSocket call and the agent-engine tool bridge returned the verified old-side range and reported a missing file as unavailable. The headless desktop exposed the accessible hunk attachment action. The selection descriptor is emitted after completed gestures, and the native highlight uses its own range. Another live run shifted the hunk by one line above the edit. The sent descriptor, label and patch header used the new range, and a subsequent sidecar reveal accepted its new line 22. With a hosted GitHub snapshot selected, a sidecar reveal returned exact and visibly switched the panel to the local file.

### 3. Capture the attachment at send time

- [x] Implement captureSelection against the displayed generation. Copy only the selected lines, preserving context, deletions, additions, old/new coordinates, path and comparison identity including the resolved base revision where available. Keep a compact identity for the selected content at selection completion. On generation change, revalidate only the selected file and hunk against the saved comparison, sides, coordinates and content fingerprint. Accept a unique identical match after an unrelated edit. Preserve the draft and ask for reselection when the selected content changed, the source/base changed, or the match is ambiguous. Avoid fingerprinting the full patch during dragging. Define byte and line ceilings using existing attachment limits; show any truncation explicitly.
- [x] Reuse existing message attachment, queue and retry paths. Freeze the capture when the user sends or queues the message. Retries reuse it. Scope each attachment descriptor to its owning conversation and draft. Deliver user selections only to the draft targeted for attachment. Model the draft attachment as empty, previewing a descriptor, dismissed for a selection, or needing reselection. Switching tabs releases view subscriptions and preserves the descriptor with the draft. Returning restores its preview. On failed revalidation block send and queue, keep the text and attachment, and offer **Reselect** or **Remove**. On successful send or queue the message owns the frozen capture. Start the next draft empty and ignore the previous selection until a fresh user gesture. A failed enqueue leaves the draft intact. Discarding a draft releases its descriptor. A capture creates no review thread.
- [x] Exercise the first integration through the main composer: select a hunk, see its attachment, ask about a removed condition, change selection, then reveal a related range from the agent. Confirm both the original question and the next draft still refer to the intended code. Keep the API usable by a future side panel.

Desktop verification used a split replacement hunk on a disposable checkout. A draft restored after relaunch and an unrelated edit. Its admitted OpenCode HTTP message contained the original question, comparison reference, deleted line and added line. A managed local-agent session queued the same capture via the sidecar, with both its context and attachment metadata intact after another edit and relaunch. The two-session in-process switch retained independent previews and text. A stale send kept the draft and removing the stale preview persisted across relaunch. A separate launcher check that forced different sessions with `--session` on successive process startups lost ordinary unsent text on the pre-companion baseline as well.

### 4. Consolidate checkout discovery

- [x] Move local checkout identity, ref discovery and resolved comparison inputs behind the native Diff service. Share locality checks and Git environment isolation with patch generation. Leave remembered preference and default-base precedence in the picker. Replace duplicate discovery calls from Review consumers. Keep existing server-side behavior for remote sessions.
- [x] Invalidate discovery only on relevant checkout/ref changes. Avoid starting Git for pointer movement, chat tokens or Review while closed. Verify nested directories, linked worktrees, detached HEAD and offline operation.

Section 4 verification used the native discovery code with a nested directory and a detached linked worktree in a disposable repository. Both shared the repository identity and resolved their own worktree root and prefix. Local refs supplied the default and request-target remote offline. Desktop and WebAssembly compiled, and all 13 guardrails passed.

### 5. Verify and document

- [x] Build desktop and web, run repository guardrails and exercise the real app without adding automated tests. Verify unified/split layouts, deleted-only hunks, stale targets, retries, tab switches, and ordinary file/comment navigation.
- [x] In split view attach a replacement hunk, move focus to chat, edit an unrelated file and send. Inspect the sent attachment for both removed and added lines. Through the agent tool reveal a deleted range while another selection is attached to the next draft. Confirm the draft is intact. Repeat with an edit to the selected lines and verify reselection; remove the preview and verify it stays dismissed.
- [x] Switch between two drafts with distinct attachments, dismiss one and restore the other. Queue and retry a question, confirming the exact capture is reused and its selection does not repopulate the next draft. After an unrelated edit, reveal the original deleted range through both agent routes with a different attachment in the next draft. Verify actual coordinates. Repeat with an ambiguous match and an unavailable target; observe the returned reason and verify viewport and draft preservation.
- [x] Repeat the baseline scenarios, report measured deltas, and investigate regressions before landing. Document the plugin contract, MCP inputs/outcomes, attachment limits and measured platform coverage. The future side-panel layout and whether it opens the same conversation or a separate one remain product decisions. In either case attachment ownership follows the targeted draft.

Runtime checks used isolated macOS dev-fast desktop runs with a real localhost OpenCode server. A sent replacement contained both sides and a deletion-only attachment contained `@@ -1,1 +0,0 @@` with its removed line. After an unrelated edit, the plugin MCP socket and agent-engine sidecar both revealed the requested original old-side line with its actual coordinates. Editing the captured patch or introducing a second identical hunk produced a stale response from both routes. Missing files returned unavailable. Existing file-view line commenting still created a thread on an untouched file and displayed its text in a native inline card after an edit and relaunch. The native desktop build, WebAssembly check, and all 13 guardrails passed. A different file stayed attached to the active composer with its text intact. A stale send retained the draft. Removing the attachment stayed effective after relaunch.

With a slow loopback provider, the busy session's queued follow-up retained its original patch through a subsequent file edit and delivery. A separate local proxy rejected one send and edited the file. The explicit Retry action issued a byte-for-byte identical JSON request. No paid model was invoked.

Temporary counters in the selection capture and comment excerpt paths observed seven descriptor updates, zero patch captures, and zero excerpt requests during a desktop drag sequence. An explicit send on a 1,200-line replacement took 308 microseconds for one bounded capture, including revalidation and serialization, and produced 65,388 bytes with a truncation marker. This is a single macOS dev-fast sample. The counters were removed after copying the instrumented binary.

### Measured performance on macOS

Five paired headless dev-fast runs used 100 files, 2,000 replacement hunks and 200 findings. The table shows medians across the five runs. Frame percentiles cover the 30-second measurement interval. Memory values come from the desktop monitor at the end of each run.

| Condition | CPU frame p95 before / after | CPU frame p99 before / after | Physical footprint before / after | Live heap before / after |
| --- | --- | --- | --- | --- |
| Review closed | 2.63 / 2.54 ms | 2.78 / 2.67 ms | 355 / 345 MB | 55 / 54 MB |
| Review open, dragging | 7.61 / 7.58 ms | 16.86 / 17.02 ms | 358 / 351 MB | 59 / 57 MB |

The first refactor build repeatedly launched Git while idle. On macOS, cloning the real index for a private diff index generated a source-index filesystem event that scheduled another diff. The corrected provider reads the real index directly for tracked-only comparisons and uses a private byte copy for intent-to-add entries when untracked files exist. All five corrected drag intervals recorded zero Git launches. A separate untracked-file run also recorded zero launches during dragging.

The corrected open p99 median in the first five samples exceeded the highest initial baseline p99 by 0.06 ms, triggering two more open runs per build. Corrected p99 was 16.42 and 16.74 ms with zero Git starts in each interval. Both additional baseline runs exhibited the intermittent index refresh loop, so they cannot isolate a submillisecond rendering difference. The elevated corrected p99 did not reproduce.

One paired local streaming replay delivered all 64 chunks with inline findings and five drag gestures. The measured physical footprint was 376 / 370 MB and the live heap was 67 / 63 MB before / after. This single sample confirms functional coverage. Headless frames use a virtual presentation clock. Hardware input-to-present latency, exported windowed memory breakdowns and release-window footprint remain unverified. The sampled headless footprints exceed the repository's 200 MB target.

### Independent follow-up — finding placement terminology

Schedule this API cleanup separately from companion delivery. Capture and reveal use the Diff contract directly.

- [ ] Expose line as the explicit local finding placement, accepting existing inline calls as an alias. Preserve hosted snapshot validation, serialized records, and explicit promotion/resolution. Update both plugin and sidecar tool schemas. Keep conservative excerpt matching; measure projection before considering an index.
