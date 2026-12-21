# Selection composer

Replace **Add comment** and **Quote** with a single floating row. Use the main composer’s background and a subtle shadow. Show **+** until the field contains a non-whitespace character, then show the main composer’s up-arrow button.

```ui
box On selection
  row
    field Add a comment…
    button {primary} +
box While holding ⌥
  row
    text Make this configurable.
    button {primary} +
box After the source scrolls away
  text “The client retries the request after 30 seconds.”
  row
    text Make this configurable.
    button {primary} ↑
```

**The highlight provides context.** Keep the current reveal delay and placement near the selection. Start at the current editor width of 320 pt and shrink to fit narrow panes. Grow away from the highlight as text wraps. If the source scrolls away while you’re writing, pin the row to the nearest pane edge and show a one-line excerpt. Hide the excerpt when the source returns.

**Selection leaves focus alone.** Copy and terminal input keep working. Click the field or use the existing comment shortcut to begin editing. Keep `@` mentions and Shift+Enter for new lines.

| Action | Result |
|---|---|
| Blank field, click + or press ⌘/Ctrl+Enter | Attach the quote to the main message without sending, queuing or steering. |
| With a comment, click ↑ or press ⌘/Ctrl+Enter | Send the selection and comment. Leave the main message untouched. |
| ⌥/Alt-click or press Enter | Add the selection and optional comment to the main message. |
| Hold ⌥/Alt | Change ↑ to + in place. |

Use **Send selection · ⌘Enter** in the arrow tooltip and **Add to message · Enter** on the plus. While the agent is busy, the arrow shows **Queue** or **Steer** according to the existing delivery behavior.

**Protect unfinished work.** I’d dismiss an empty row on Escape or an outside click. If you’ve typed something, keep it attached to the original selection until you send, add, or explicitly discard it. If sending fails, keep the text and show Retry.

**Implementation and live review.** Share the row across chat, terminal, files, and reviews. Keep their existing selection anchors and source metadata. Use an explicit state machine for reveal, editing, sending, and failure. File comments currently require text, so an empty submission needs to carry the selected code as a quote. I’d check that path alongside copying, streaming, scrolling, narrow split diffs, and sending with an unrelated message already in the composer.
