# Inline terminal

`!` opens a real terminal inside the composer for every harness. It starts in the draft’s project folder or the session’s worktree, on the same machine as the workspace. OpenCode keeps its existing behavior under **Run shell command**.

```text
┌ fish · project                                     ┐
│ ❯ git status --short                               │
│  M src/main.rs                                     │
│ ❯ cargo check                                      │
│ error[E0308]: mismatched types                     │
│ ❯ ▏                                                │
└────────────────────────── Esc  Return to message ───┘
```

Enter runs commands in the same shell, so `cd`, aliases, and environment changes carry over. While a program is running, it receives Esc. At the shell prompt, Esc returns to the draft with every completed command in order.

```text
┌ Terminal · 2 commands                              ┐
│ ▸ git status --short          1 line    exit 0   × │
│ ▾ cargo check                18 lines   exit 101 × │
│   error[E0308]: mismatched types                   │
│   …                                                │
└────────────────────────────────────────────────────┘
Why did this break after my edit? ▏             Send ↵
```

Each row expands to show exactly what the model will receive. Removing a row excludes the command and its output. Sending uses the composer’s existing send or queue behavior. The model receives one message with the question and the remaining results, even if some commands failed. Retrying a failed send reuses the captured text.

## How I’d build it

I’d reuse Zerune’s Ghostty terminal and extend its shell integration to capture command text and output. The current integration records timing and exit status. The plugin API alone doesn’t expose the command transcript. I’d carry the results through the existing terminal quote path, which already reaches Codex and Claude. That avoids adding a shell executor to each harness.

I’d exclude login banners, prompts, and control sequences. For long output, I’d keep the beginning and end, mark the omitted lines, and show the exact preview before sending. If the shell can’t identify command boundaries, I’d offer a single editable transcript with a clear warning. If the workspace has no terminal service, I’d show that limitation and keep the draft intact.

I’d verify this live across OpenCode, Codex, and Claude by running two commands, removing one result, and checking what arrives. I’d also check failed commands, switching drafts, and retrying a send.
