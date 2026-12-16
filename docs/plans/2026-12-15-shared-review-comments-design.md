# Shared review comments

**One comment in both views.** Add a comment on `main.go:92` from Files or Review. It appears inline in both, even if the file has no changes or Review has never opened. The same gutter action works in either view. Resolving the comment in one view removes it from both open lists and decrements the count once.

**The composer references the comment.** Your new comment appears as an attachment to the next prompt. Sending or detaching it leaves the comment open. A failed send restores the attachment without creating a second comment. Agent findings appear in both views without attaching themselves to your next prompt.

**Locations follow the code.** Save the repository path, line range, source excerpt, and file version when available. If an agent gives only a path and range, read the corresponding source without requiring a loaded diff. After edits, follow a unique match. If the code changed, disappeared, or has several matches, show the original location and saved excerpt under the file. Keep deleted lines on the old side of Review and avoid pinning them to unrelated lines in Files.

**Review header.** Keep the existing comment icon in the Review header and add a small count directly beside it. No new button or “Comments” text label. Clicking the icon opens the filtered continuous view in one click from either reading mode. General comments appear first, followed by comments grouped by file. The tree contains only files, including unchanged files with comments. Count each open comment once, including general and unmatched comments. With zero comments, the button still opens an empty view. A second click returns to the full continuous view. Selecting Single file clears the filter.

**Implementation and verification.** Reuse the session’s existing local review store. Files, Review, and composer attachments share the comment ID. This avoids syncing separate copies after edits or sends. Hosted PR and MR comments keep their existing snapshot rules. Verify live with Review closed, an unchanged file, moved and ambiguous lines, a failed send, and a session containing only general comments.
