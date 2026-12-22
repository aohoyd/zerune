# Forge comments in branch Review

The approved interaction reference is **Prototypes/Forge comments** in the [Zerune playground](../../apps/desktop/src/stories/prototypes/forge_comments.rs). The latest mockup replaces the original single-comment confirmation screen.

## Reading comments

Use blue for **You** on local comments, published comments and replies. Match the signed-in account on the same Forge host by numeric ID. Keep the original username available on hover. Show the username when identity is unknown. Use neutral cards for other reviewers. Reserve amber for warning findings and location badges such as **Outdated**.

Restore matching cached threads immediately, including expanded replies. For 60 seconds, skip repeat discussion reads. Refresh older data in place. Refresh on demand and after publication.

## Posting one comment

Keep the existing icon controls, including **Discuss** and the overflow menu. Click the local comment body to edit it. The post button uses the current Forge’s monochrome logo in the same muted color as its neighbors.

The first click shows the destination, a blue checkmark in the same position and a cancel control. The second click posts the saved text. Stay in the diff and show **Posted** on success. Cancel or switch tabs to clear confirmation. Keep editors for new comments and replies. If the location is no longer valid, require an explicit choice before posting a general comment.

## Sending a review

Choose **Review & send** to see open, unsent comments from this session grouped by file. Start with nothing selected. **Select all** covers eligible comments only. Show the account, destination, locations and full text. Separate comments that need a new location. Keep findings and replies on their individual actions.

Submit the selected GitLab comments as one review. When selective publishing is unavailable or unverified, offer **Stage in GitLab**. Upload only the selection as private drafts and open the MR. Warn that submitting there can include other drafts. Keep the **Staged** label until publication is verified.

Group GitHub inline comments into one review. Identify general comments that will post separately. Keep the standalone request page’s drafts separate. Recover uncertain delivery before retrying and never resend confirmed comments.
