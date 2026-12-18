## Proposed design

**Open a PR.** Selecting a row opens the full-page workspace from the mock, with **Changes** selected. Back restores the list, search, filters, and scroll position. The page shows loading and retry states immediately, even when no chat is active. Opening a PR leaves the checkout untouched.

**Review code.** The PR page owns the header, Overview, Changes, and Discussions. Changes embeds chat’s Review component. The mock’s custom diff toolbar and progress bar go away. Both places use the same file tree, reading modes, Viewed controls, and discussion cards. Selecting a thread in Discussions reveals its line in Changes. Outdated threads stay readable even when the line is gone.

**Publish a review.** Comments and replies default to private PR drafts. **Post now** publishes one item after preview. **Review (3)** opens the pending items and summary, with Comment, Approve, and Request changes where the provider and your permissions allow them. If only part succeeds, Zerune shows what posted and retains the rest. If the result is uncertain, it checks the remote thread before retrying.

**Ask an agent.** A regular chat opens with Review pinned to the same snapshot. The composer includes the selected context. You choose which private drafts to attach before sending. **Back to PR** restores your file, scroll position, and thread.

**Handle new commits.** A banner offers **Update**. The revision stays pinned until you accept. Zerune checks again before publishing and warns if the PR changed. Updating preserves Viewed on unchanged files and flags drafts that need a new location. Approval of a newer revision requires opening that revision first.

**Implementation and verification.** The change-request plugin owns the page, revision, and drafts. It supplies a multi-file snapshot to Review in place of the current single-file preview. I’d verify the opening bug in the live app first, then inspect the shared controls, chat round trip, and revision changes on wide and narrow layouts. No real review would be published during verification.

The main assumption is that the full-page layout you liked should apply at every window width. That keeps the entire width available for a split diff.
