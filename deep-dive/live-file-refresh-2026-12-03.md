# How a save reaches Review and Files

Reopening a tab forced Rune to fetch fresh data. Both tabs already knew how to refresh in place, but the server’s file subscriptions covered individually opened files. A new file has no tab to subscribe to it, and selecting a diff in Review doesn’t open the file in Files. The change adds a recursive watch on the active local workspace so those paths can trigger the same refresh handlers.

## Follow one save

Suppose an editor saves `src/main.rs` while its diff is visible. An agent writing the same path goes through the same sequence.

1. The operating system reports a change. The watcher callback records the path and wakes the UI when the batch goes from empty to nonempty. An editor may save by writing a temporary file and renaming it over the original. If any notification for a path indicates a structural change, that information survives later content notifications in the same batch. [Watcher callback](../apps/desktop/src/surfaces/files/local_watch.rs)
2. Files receives each distinct path in the batch. If the active session has the file open, Files rereads it with the existing viewer in place. A create, rename, delete, or previously unknown path also triggers a refresh of the visible tree. A hidden tree is marked stale until it’s shown. [Files change handler](../features/files/src/watch.rs)
3. Review receives one workspace change for the batch. It waits for a 100 ms quiet period and fetches the diff using the selected comparison source. This matters when an editor saves repeatedly or a tool changes several files at once. The diff engine can calculate the current result once the writes settle. [Review refresh](../features/review/src/engine.rs) · [Debounce timing](../features/review/src/lib.rs)
4. When the refetched diff changes its rows, `row_keys_version()` changes the Review plugin’s dependency version. The panel then renders the new rows. [Review rendering dependency](../apps/desktop/src/plugin_host/native/diff.rs)

## Who owns the watch

The desktop Files feature registers the watcher in the kernel. Its state moves from `Idle` through `Starting` to `Watching`. Setup runs on a worker because registering a recursive watch on a large directory can take time. Failed setup enters `Retry` for five seconds. Switching workspace roots replaces the watch. Closing the side region releases it unless a narrow Review or Files view still needs it. Checking the pending batch during a UI update costs no filesystem scan. [Feature registration](../apps/desktop/src/surfaces/files/mod.rs) · [Watcher lifecycle](../apps/desktop/src/surfaces/files/local_watch.rs)

The native desktop build uses the `notify` crate. Browser and remote sessions receive updates through the server. The local callback skips access-only notifications and paths containing `.git`, `.hg`, `target`, or `node_modules`, which keeps routine reads and build churn out of the refresh queue. [Desktop dependencies](../apps/desktop/Cargo.toml) · [Event filters](../apps/desktop/src/surfaces/files/local_watch.rs)

## What was observed

In a running macOS build, Review listed an externally created file, updated the selected diff’s line count after an edit, and removed a deleted file. Files followed a rename, displayed the last of five rapid saves, and then showed a write made through the session shell. These observations cover local disk writes from both processes. The verification used the session shell to exercise the in-session write path. Windows, Linux, and scroll-position preservation were outside that run.

## Verify a workspace switch

Use two local workspaces, A and B, that each track a file with the same relative path. Give the files distinct contents. Open the file’s diff in A, switch to B, and open the corresponding diff there. Edit both files externally while B is visible. B should show its own edit without reopening Review. Switch back to A and confirm its diff shows A’s edit.
