# Release filesystem watches for idle chats

**Design:** [Idle session watches](2026-12-08-idle-session-watches-design.md)
**Base:** dev@71b2dc2a7

## Overview and approach

Open local tabs currently contribute checkout directories in desktop checkout_tabs.rs. Visible Projects rows also contribute directories in branches/requests.rs. The sidecar already shares watches by checkout. Desktop should decide which sessions need observations and reuse existing subscription reconciliation. Implement tasks in order, mark completed items here, and verify through builds and live sessions per AGENTS.md.

## Implementation steps

### 1. Track watch eligibility in desktop

- [x] Key lifecycle by server and session ID. Use a feature-owned kernel slot and a pure transition function with view, activity, deadline, close and archive events. Use the existing viewed-session and harness activity sources, including background sessions on other local servers.
- [x] Start restored hidden quiet chats idle. Enter CoolingDown once on loss of the last reason to stay awake. Schedule the nearest five-minute deadline using the platform clock. Recheck current state on timer delivery. Remove closed/archived entries even if a turn completion arrives late.
- [ ] Build desktop and observe deadline cancellation on a quick switch, hidden turn completion, and a background turn starting while idle.

### 2. Reconcile checkout demand and retain display data

- [x] Filter checkout_tabs.rs subscriptions by eligibility and include changes in eligibility in subscription invalidation. Retain the sidecar’s existing shared-root and client disconnect cleanup.
- [x] In branches/requests.rs and its Projects consumer, decouple displayed branch and forge data from active subscription state. Idle rows read the last known value, or show the existing empty state. Bound retained data to existing consumers and clear it on removal.
- [x] Reacquire a fresh snapshot on wake, including when a shared root stayed live. Reuse a current shared result where possible. Reject obsolete forge completions after branch switches, sleep and removal. Keep PR/MR refresh event-driven.
- [x] Build desktop and sidecar. With Projects visible, use two chats in one checkout and a third in another. Observe idle forge activity and refresh after an external branch switch during sleep.
- [ ] Measure the native sidecar checkout watcher count across last-owner release and wake.

### 3. Release and restore open-file watches

- [x] Extract the watch-release portion of features/files/src/watch.rs::forget_session. Preserve file tabs, video authorization and unsaved buffers on idle. Send DELETE only for the last holder through the owning server connection. Serialize subscription changes per server, directory and path so a delayed DELETE cannot overtake the POST from a rapid wake.
- [x] Reconcile eligibility on open/show, background wake, reconnect and server switches. Prevent idle sessions from reacquiring watches via incidental events. Re-arm eligible holders after a reconnect, preserving remote behavior and cold restored sessions.
- [x] Mark cached reads stale on release. Refresh visible contents safely on wake and defer other reads until shown. Preserve the active-view ownership of surfaces/files/local_watch.rs.
- [ ] Build and run with a shared open file. Modify it while both chats sleep, revisit one and observe refreshed content. Wake a chat during an in-flight release, then edit externally and confirm updates still arrive. Repeat across reconnect and with unsaved edits.

### 4. Verify the integrated lifecycle

- [x] Exercise the full five-minute interval in the live app with Projects open. Verify branch, badge and open-file resources separately with runtime logs or temporary local instrumentation.
- [ ] Check close/archive during cooldown, background work across tabs, same-directory sharing, restore, and wake after checkout deletion or unavailable forge. Ensure chat transport stays connected while watches sleep.
- [x] Build desktop and check the web target for shared wiring. Run repository guardrails and record the results here.

## Live verification on macOS

- Built the native desktop and exercised it through Rune Drive with isolated local OpenCode servers, temporary Git repositories, and a deterministic local forge response.
- Two quiet chats shared an open file in one checkout. Projects stayed visible. The server received the last-holder DELETE 300 seconds after hiding the last chat. After an external branch switch, both idle rows kept the previous branch and PR badge. Opening one chat refreshed the branch and file contents.
- A loopback proxy held the last-holder DELETE for five seconds. The replacement POST reached OpenCode after the DELETE completed. A subsequent external edit appeared in the already-open file viewer. OpenCode needed to run outside the macOS sandbox to publish native filesystem events.
- Interrupting the event stream caused a reconnect and a new watch POST. An external edit then appeared in the viewer. Archiving the chat during cooldown removed its row and sent the last-holder DELETE immediately.
- Restoring the profile with a different checkout selected left prior quiet Projects rows cold. There was no watch POST or forge call for that checkout until a row was opened. Waking a chat whose repository directory had been moved showed no checkout badge for that row. Restoring the directory recovered the branch.
- Repeated the race at the end of a real five-minute cooldown with Projects open. During the delayed unsubscribe, an external switch and edit left the cached row intact. Waking immediately displayed the new branch and file. The proxy delivered the rearm POST only after the delayed DELETE completed, and another external edit appeared live without revisiting the chat.
- The server DELETE confirms open-file watch release. Measuring native sidecar checkout watcher counts remains pending.
- Live checks remain pending for an edit between the wake reread and watch registration, a routed subagent using its parent’s file strip, a model-backed background turn, editable unsaved text, and sharing across two windows in one process.
- The pinned wasm32 web check and all 12 repository guardrails passed after the review fixes.
