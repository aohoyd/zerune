# Render Markdown in plan review

**Goal:** Read formatted plans while commenting on exact source lines.

**Architecture:** Derive per-line presentation data once when installing a proposal. Render that data inside the existing virtualized review rows. SourceLines remains authoritative for numbering and submitted feedback.

**Tech stack:** Rust, Rune, rune-kit and the existing Markdown style palette.

**Design:** [Approved interaction design](2026-12-04-plan-review-markdown-design.md)

**Base:** dev@8202b25e

## Context and approach

The desktop review in apps/desktop/src/surfaces/plan_review/mod.rs captures the original line text when creating feedback. Its sibling view.rs mounts measured bands of rows. The file viewer in features/files/src/markdown.rs demonstrates the shared Markdown styling, but mounts a whole document. Use regular development with live app verification per AGENTS.md.

## Implementation steps

### 1. Derive formatting for each original line

- [ ] Inspect the pinned Rune parser for source ranges. If it only returns rendered text or elements, use pulldown-cmark’s offset iterator, matching the version in crates/session-view/Cargo.toml.
- [ ] Build a presentation for each SourceLines row in present(), parsing the complete proposal once. Use original byte offsets for line membership, including CRLF and non-ASCII text. For decoded entities and escapes, map through the event’s source span.
- [ ] Preserve multiline emphasis, list nesting, literal fenced contents, muted fence rows and blank lines. Display source text for constructs whose formatting cannot yet be represented faithfully.
- [ ] Build the desktop crate to verify parser and review integration.

### 2. Draw formatted content inside the existing row

- [ ] Consult the official OpenCode Markdown presentation and cite the relevant source at the styling site. Reuse Rune’s theme styles for headings, lists, emphasis and code.
- [ ] Replace the plain source text child in line_row with wrapping styled content. Retain the gutter, keyed row, editor, note bubble and measured bands. Resolve palette colors during drawing.
- [ ] Build with cargo build -p opencode-desktop and open a review in the app. Check heading styles, nested list indentation, literal code and muted fences. Inspect multiline emphasis across a band boundary and wrap a long line by narrowing the panel.

### 3. Verify comment anchors and decisions

- [ ] Add and edit notes on a paragraph continuation, a blank line and a closing fence. Scroll away and return, resize the panel and reopen the same proposal. Verify the line number and note placement.
- [ ] Submit feedback on a formatted line and confirm the receiving agent gets the original source excerpt and line number. Verify approval on a proposal without notes.
- [ ] Open a disposable workspace Markdown file with `review_plan`. Edit the file on disk, then submit an empty composer to approve the displayed revision. Confirm the calling command keeps waiting and Plan Review shows the edited text. Approve the new revision and confirm the command receives the approval.
