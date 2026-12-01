# Reviewing an upstream range

For each affected subsystem, inspect the upstream commits with `git show --no-ext-diff` and compare the same paths in the fork against their common base. Follow renamed symbols and production call sites into fork-owned files. Classify each finding as a textual conflict, a silent break, a fix to port, or upstream functionality that overlaps a fork feature. Cite both entry points and the action that would expose a difference.

| Subsystem | Behavior to follow across the boundary |
| --- | --- |
| Local sessions | Follow open, history replay, send, steer, stop, permission replies, archive and delete into the owning backend. Include restored tabs, in-flight server page reads, and ordinary OpenCode sessions. |
| Models and delegation | Check model selection and effort for local harnesses and server models. Follow tool visibility and call-time enforcement for local sidecars, remote endpoints and browser sessions. Preserve parent/child limits. |
| Projects sidebar | Compare project and Recent modes, pinned order, branch status, archive controls and ordinary tabs. Render the `sidebar-project-panel` and `sidebar-recent` scenes for shared row changes. |
| Desktop, web and plugins | Check feature registration, native-only hooks, web compilation, built-in plugin discovery and persisted settings. Follow changes in shared crates through their other embedders. |
| PR/MR reviews | When Review or the plugin contract changes, trace request selection, draft snapshot binding, inline findings and publication acknowledgements through `plugins/change-request`, `plugins/review` and `apps/desktop/src/plugin_host/services/comments/reviews`. Open a PR or MR, select a changed file, add a local inline finding, switch session tabs and return. Confirm the finding still marks the same snapshot, file, side and line. Open different requests in two windows, close one window, then select another changed file in the other. Check that the request title, file list and preview still match that window’s request. |
| Distribution | Check sidecar discovery in a development checkout and beside the packaged binary. Inspect macOS staging/signing, Linux packaging and Windows installer paths together with the standalone manifest and lockfile. |

When upstream supplies an equivalent implementation, compare saved-data compatibility, UI actions and platform coverage before removing a fork hook. Record any meaningful choice and the fixture or live observation that confirmed it.
