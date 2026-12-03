# Local coding agents

In a desktop **New session** draft, open the model picker and choose a model under **Codex** or **Claude Code**. Rune uses the CLI installed and signed in on this machine. The flyout beside each model lists its reasoning efforts. Its replies and tool calls appear in the timeline, and requests for input use the question dock.

The agent picker lists the access modes supported by the selected harness. Choosing access in a draft saves the default for future drafts using that harness. When the harness supports **Plan mode**, you can toggle it independently of access. OpenCode chats use the server’s agents and permission settings.

The context indicator shows how much of this conversation’s context window is in use. **Week** shows the percentage of the signed-in CLI account’s weekly allowance remaining. **Usage unavailable** means the harness supplied no weekly figure.

Attach a file, an image, a selection, or a file-review comment to a local chat. You can send a comment on its own. Rune includes its file and line context in the prompt.

In plan mode, proposals open in the session’s **Plan Review** tab. Select a line to add a comment. **Approve** starts implementation. With comments, the button changes to **Reject** and sends the feedback for revision. A planning command can also open a saved Markdown file with the session’s `review_plan` MCP tool. Approving a saved file returns the decision to that command.

A chat can delegate through Rune’s MCP tools to a child using another agent. Children share the selected checkout by default. Request an isolated worktree when the child should edit independently. Open a child from the parent timeline to inspect its work. The parent can wait for the reply or send another message.

Rune stores these chats in its application data directory. **Keep running in the background** controls whether their active turns continue after quitting the desktop app.
