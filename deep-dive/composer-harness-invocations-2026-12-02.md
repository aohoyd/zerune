# From the composer to Codex and Claude

Generated 2026-12-02 · Mid level · Compact

Rune already used Zeron’s Codex and Claude adapters. The missing information was what the user had picked. The native send path passed the visible editor text to the sidecar. A leading `/review` has enough information for Codex to recognize a command. A label such as `$release-check` alone cannot identify which project's skill file the user selected.

## What changed in Rune

1. **Discovery follows the active harness and directory.** Opening `/` lists the harness’s commands followed by its enabled skills. Opening `$` lists only enabled skills. Picking a skill through either trigger carries the same skill identity. A draft supplies its project directory. For an existing session, the sidecar looks up the harness and directory in its session store. Each row carries a display name, description and canonical invocation link. Rune caches the rows by harness, directory and trigger, and checks the request ID before accepting a reply. This keeps a slow lookup from replacing a newly opened list. [Desktop picker](../apps/desktop/src/session/agents/invocations.rs) · [Sidecar catalog](../apps/agent-engine/src/driver.rs)

2. **Picking inserts an editable draft with a marked token.** The token is an editor pill with a visible label, a byte range, and a hidden ID containing the harness and canonical link. You can pick `/review`, then type `check the migration` before sending. On submit, Rune copies surrounding text verbatim and substitutes a link for each marked range. If the draft contains two occurrences of `$release-check` and only one was picked, only that occurrence gets encoded. [Selection and encoding](../apps/desktop/src/session/agents/invocations.rs)

3. **The sidecar prepares the prompt once.** The desktop sends readable `text` and, when there are invocations, an additional `encoded` prompt. The sidecar journals the readable text, validates the selections against the owning harness and converts the encoded prompt using Zeron’s `harness_prompt`. The converted prompt goes into either a fresh run or a follow-up delivered to an already-running process. Reopening the transcript shows the label the user saw. [Session delivery](../apps/agent-engine/src/service.rs)

## How Zeron does it

Zeron’s desktop composer calls `chat.invocations` with the harness and target chat or project. It caches the catalog by harness, device and place. When the picker reopens, it can show the previous rows while it refreshes. Choosing a row records a mapping from its visible token to its canonical link. At send time, the Luau composer scans the draft for matching tokens at word boundaries. A repeated occurrence can therefore inherit the same selection. Rune binds the identity to each individual editor pill. [Zeron composer](https://github.com/zeronsh/zeron/blob/ae294f5342e53e1e25a28165e168bf7d7412b467/apps/zgx/ui/screens/chat/invocations.luau)

The shared link is ordinary Markdown with a `zeron-invoke:` destination containing a hex-encoded JSON value. A command carries its name. A skill also carries its path and, when the harness advertises one, a native command mapping. That lets the engine defer provider-specific conversion until it knows the destination. [Invocation format and conversion](https://github.com/zeronsh/zeron/blob/ae294f5342e53e1e25a28165e168bf7d7412b467/crates/proto/src/invocation.rs)

| What the user sends | What reaches the harness |
|---|---|
| Codex `/review check the migration` | The adapter recognizes the leading command and issues `review/start` with “check the migration” as the review instructions. |
| Codex with a picked `$release-check` | The canonical link reaches the adapter, which can add a structured skill input with the selected name and path. |
| Claude with a picked `$release-check` at the start | If Claude advertises a native command for this skill, the converter emits that slash command and preserves the following arguments. A file-backed skill without a native command becomes an explicit instruction with a link to its skill file. |

During implementation, Codex executed a picked skill on first and follow-up turns and completed `/compact`. It returned review text for `/review`, but Rune did not receive a turn-completion event during verification. Claude returned its command and skill catalogs, then requested sign-in when asked to execute a turn.
